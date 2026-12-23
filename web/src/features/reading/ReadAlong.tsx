import {
  Fragment,
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { flushSync } from "react-dom";
import { Button } from "../../ui/Button";
import { Icon } from "../../ui/Icon";
import type { Bookmark } from "./data";
import type { Snapshot } from "../history/snapshot";
import { paragraphs } from "../history/paragraph-offsets";
import { sectionUrl, type Api } from "../library/data";
import type { SectionAudio } from "../tts/audio-data";
import { usePlayer, usePlayerState } from "../player/PlayerProvider";
import { sectionPlayLabel } from "../player/entry-copy";
import { clearNavigationScroll, consumeNavigationScroll, navigationVisit } from "../navigation/navigation";
import { cueAt, overlaps, paragraphCue, type Cue } from "./read-along-data";
import {
  clearReadAlongLocate,
  currentReadAlongLocate,
  subscribeReadAlongLocate,
  type ReadAlongLocateRequest,
} from "./read-along-locate";
import {
  firstTextLineRect,
  getMaxScroll,
  getScrollTarget,
  getScrollTop,
  getViewportRect,
  isElementScroll,
  scrollReaderTo,
  useMobileScrollLayout,
} from "./scroll";
import { useReadAlong } from "./useReadAlong";
import {
  cancelWarningLocate,
  clearWarningLocateFailure,
  clearWarningLocate,
  currentWarningLocate,
  currentWarningLocateFailure,
  subscribeWarningLocate,
  subscribeWarningLocateFailure,
} from "./warning-locate";
import { revisionIndex, textNodeIndex } from "./word-timings";
import "./ReadAlong.css";

function paragraphAt(ps: { start: number }[], offset: number) {
  let lo = 0, hi = ps.length - 1, found = -1;
  while (lo <= hi) { const mid = (lo + hi) >>> 1; if (ps[mid].start <= offset) { found = mid; lo = mid + 1; } else hi = mid - 1; }
  return found;
}

type ReadingParagraphProps = {
  sectionId: string;
  revisionId: string;
  index: number;
  start: number;
  text: string;
  isBlock: boolean;
  isTapped: boolean;
  hasBookmark: boolean;
  isActive: boolean;
  matching: boolean;
  isRoving: boolean;
  bookmarkBusy: boolean;
  onParagraphPointerDown: (
    e: ReactPointerEvent<HTMLParagraphElement>,
    start: number,
  ) => void;
  onParagraphClick: (
    e: ReactMouseEvent<HTMLParagraphElement>,
    index: number,
    start: number,
    text: string,
  ) => void;
  onParagraphKeyDown: (
    e: ReactKeyboardEvent<HTMLParagraphElement>,
    index: number,
  ) => void;
  onBookmarkClick: (
    e: ReactMouseEvent<HTMLButtonElement>,
    start: number,
  ) => void;
};

export const ReadingParagraph = memo(function ReadingParagraph({
  sectionId,
  revisionId,
  index,
  start,
  text,
  isBlock,
  isTapped,
  hasBookmark,
  isActive,
  matching,
  isRoving,
  bookmarkBusy,
  onParagraphPointerDown,
  onParagraphClick,
  onParagraphKeyDown,
  onBookmarkClick,
}: ReadingParagraphProps) {
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const showIcon = isActive || hovered || focused;
  return (
    <p
      id={`reading-${sectionId}-${revisionId}-${start}`}
      className={`reading-paragraph ${isBlock ? "rl-block" : ""} ${isTapped ? "tapped" : ""} ${text ? "" : "rl-empty"}`}
      data-start={start}
      data-has-bookmark={hasBookmark}
      data-bookmark-active={isActive}
      tabIndex={matching ? (isRoving ? 0 : -1) : -1}
      onPointerEnter={(e) => {
        if (e.pointerType !== "touch") setHovered(true);
      }}
      onPointerLeave={(e) => {
        if (e.pointerType !== "touch") setHovered(false);
      }}
      onPointerDown={(e) => onParagraphPointerDown(e, start)}
      onClick={(e) => onParagraphClick(e, index, start, text)}
      onKeyDown={(e) => onParagraphKeyDown(e, index)}
    >
      <span className="reading-paragraph-text">
        {text || <br aria-hidden="true" />}
      </span>
      <Button
        variant="icon"
        aria-label={`为第 ${index + 1} 段添加书签`}
        aria-disabled={bookmarkBusy}
        aria-description={bookmarkBusy ? "正在处理，请稍候" : undefined}
        title={bookmarkBusy ? "正在处理，请稍候" : undefined}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        onClick={(e) => onBookmarkClick(e, start)}
      >
        {showIcon ? <Icon name="bookmark" /> : null}
      </Button>
    </p>
  );
});

export function ReadAlong({
  api,
  bookmarks = [],
  bookmarkBusy = false,
  snapshot,
  enabled,
  audio,
  audioError = false,
  activeParagraph,
  setActiveParagraph,
  suspended,
  routeReady = true,
}: {
  api: Api;
  bookmarks?: Bookmark[];
  bookmarkBusy?: boolean;
  snapshot: Snapshot;
  enabled: boolean;
  audio: SectionAudio | null;
  audioError?: boolean;
  activeParagraph: number;
  setActiveParagraph: (n: number) => void;
  suspended: boolean;
  routeReady?: boolean;
}) {
  const player = usePlayer(),
    state = usePlayerState(),
    rendition = state.rendition;
  const { body, section } = snapshot,
    ps = useMemo(() => paragraphs(body.text), [body.text]);
  const mobileLayout = useMobileScrollLayout();
  const track = state.queue[state.index];
  const locateRequest = useSyncExternalStore(
    subscribeReadAlongLocate,
    currentReadAlongLocate,
  );
  const warningRequest = useSyncExternalStore(
    subscribeWarningLocate,
    currentWarningLocate,
  );
  const warningFailure = useSyncExternalStore(
    subscribeWarningLocateFailure,
    currentWarningLocateFailure,
  );
  const currentVisitId = navigationVisit().id;
  const routeRevision =
    typeof location !== "undefined"
      ? new URLSearchParams(location.search).get("revision")
      : null;
  const snapshotMatchesRoute =
    routeReady &&
    (routeRevision
      ? body.revision_id === routeRevision
      : body.revision_id === section.current_revision.id);
  const locateMatchesPage =
    snapshotMatchesRoute &&
    !!locateRequest &&
    locateRequest.visitId === currentVisitId &&
    locateRequest.sectionId === section.id;
  const currentText =
    snapshotMatchesRoute && !suspended && body.revision_id === section.current_revision.id;
  const audioMatchesPage =
    audio?.section_id === section.id &&
    audio.current_revision_id === section.current_revision.id;
  const audioIncludesPlayer = audioMatchesPage && audio.items.some((r) => r.id === rendition?.id);
  const playerMatchesText =
    currentText &&
    !state.error &&
    track?.id === section.id &&
    !!rendition?.id &&
    rendition.revision_id === body.revision_id;
  const locateIdentityMatches =
    locateMatchesPage &&
    playerMatchesText &&
    ["ready", "playing", "paused", "ended"].includes(state.phase) &&
    !!locateRequest.renditionId &&
    rendition.id === locateRequest.renditionId;
  const locateEligible = locateIdentityMatches && audioIncludesPlayer;
  const followScope = enabled && playerMatchesText && (!audio || audioIncludesPlayer);
  const followEligible = followScope && audioIncludesPlayer && ["ready", "playing", "paused"].includes(state.phase);
  // Keep the viewed section's map through a source switch. Only the matching
  // player may drive highlighting, scrolling and explicit player location.
  const otherSection = !!track && track.id !== section.id;
  const effectiveAudio = audio?.items.find((r) => r.is_current_revision && r.id === audio.effective_rendition_id);
  const canLoadPageTimings =
    enabled && currentText && audioMatchesPage && effectiveAudio?.revision_id === body.revision_id &&
    (otherSection || state.phase === "loading");
  const timingRendition = followEligible || locateEligible ? rendition : canLoadPageTimings ? effectiveAudio : undefined;
  const textIndex = useMemo(() => revisionIndex(body.text), [body.revision_id, body.text]);
  const timingIdentity = useMemo(() => ({section:section.id,revision:body.revision_id,current:section.current_revision.id}), [section.id,body.revision_id,section.current_revision.id]);
  const { value, error, retry, status: alignmentStatus, audioIncomplete } = useReadAlong(
    api,
    !!timingRendition,
    timingRendition?.id,
    `${section.id}:${body.revision_id}:${section.current_revision.id}:${audio?.current_revision_id ?? ""}`,
    textIndex,
    timingIdentity,
  );
  const hasCssHighlight =
    typeof CSS !== "undefined" &&
    !!CSS.highlights &&
    typeof Highlight !== "undefined";
  const wordMode = value?.quality === "word" && hasCssHighlight;
  const hasFallbackChunks =
    (value?.fallbackChunks?.length ?? 0) > 0 &&
    value?.fallbackChunks?.at(-1)?.end_char === body.char_count;
  const wordParagraphFallback =
    !wordMode &&
    value?.quality === "word" &&
    !hasFallbackChunks &&
    value.chunks.length > 0;
  const visibleCues =
    wordMode || wordParagraphFallback
      ? value?.chunks
      : value?.fallbackChunks ?? value?.chunks;
  const currentAudio = effectiveAudio ?? audio?.items.find((r) => r.is_current_revision && !r.repair_of);
  const timingsValid =
    !!timingRendition &&
    value?.rendition_id === timingRendition.id &&
    value.revision_id === body.revision_id &&
    value.current_revision_id === section.current_revision.id &&
    value.section_id === section.id &&
    ["chunk", "word"].includes(value.quality) &&
    (wordMode || wordParagraphFallback
      ? value.chunks.length > 0
      : visibleCues?.at(-1)?.end_char === body.char_count);
  const matching = followEligible && timingsValid;
  const canPlayParagraph = timingsValid && (followEligible || otherSection);
  const locateReady = locateEligible && timingsValid;
  const cues = useMemo(() => (canPlayParagraph ? visibleCues! : []), [canPlayParagraph, visibleCues]);
  const locateCues = useMemo(
    () => (matching || locateReady ? visibleCues! : []),
    [matching, locateReady, visibleCues],
  );
  const index = matching ? cueAt(cues, (wordMode ? player.mediaElement?.currentTime ?? state.position : state.position) * 1000) : -1,
    cue = cues[index];
  const identity = `${section.id}:${body.revision_id}:${timingRendition?.id ?? rendition?.id ?? ""}`;
  const [holdIdentity, setHoldIdentity] = useState<string | null>(null),
    [roving, setRoving] = useState(0),
    [tapped, setTapped] = useState<number | null>(null),
    [announcement, setAnnouncement] = useState({ message: "", sequence: 0 });
  const hold =
    holdIdentity !== null &&
    holdIdentity === identity &&
    followScope &&
    state.phase === "playing";
  function announce(message: string) {
    setAnnouncement((previous) => ({
      message,
      sequence: previous.sequence + 1,
    }));
  }
  const root = useRef<HTMLDivElement>(null),
    row = useRef<HTMLDivElement>(null),
    tappedAt = useRef(0);
  const rangeFor = useRef<ReturnType<typeof textNodeIndex>>(null);
  const paragraphElements = useRef<HTMLElement[]>([]);
  useLayoutEffect(() => {
    rangeFor.current = root.current ? textNodeIndex(root.current, textIndex) : null;
    paragraphElements.current = Array.from(root.current?.querySelectorAll<HTMLElement>('p[data-start]') ?? []);
    return () => { rangeFor.current = null; paragraphElements.current = []; };
  }, [textIndex, section.id, body.revision_id]);
  const pointerFocus = useRef<HTMLElement | null>(null);
  const pointerSelection = useRef(false);
  const pendingFollow = useRef<string | null>(null);
  const explicitFollow = useRef<string | null>(null);
  const followFrame = useRef<number | null>(null);
  const locateFrame = useRef<number | null>(null);
  const transportIntent = useRef(false);
  const transportScroll = useRef(false);
  const transportRelease = useRef<number | null>(null);
  const readerTouch = useRef(false);
  // Only the interrupted native follow owns this anchor, until its existing
  // settled-scroll boundary. Fresh input and invalidation revoke it.
  const actionAnchor = useRef<{ identity: string; top: number } | null>(null);
  const settleAction = useRef<() => void>(() => {});
  const settleWordFollow = useRef<() => void>(() => {});
  const previousFollow = useRef<{
    identity: string;
    index: number;
    active: boolean;
    inFlight: boolean;
  } | null>(null);
  const ownScroll = useRef(false),
    ownSmoothScroll = useRef(false),
    ownedScrollTarget = useRef(0),
    scrollTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined),
    expiry = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const getMain = () => root.current?.closest<HTMLElement>(".section-main");
  const paragraph = (i: number) =>
    paragraphElements.current[i];
  const first = useMemo(
    () =>
      !cue
        ? -1
        : wordMode || wordParagraphFallback
          ? paragraphAt(ps, cue.start_char)
          : ps.findIndex((p) => overlaps(cue, p.start, p.text)),
    [cue, ps, wordMode, wordParagraphFallback],
  );
  const bookmarkedStarts = useMemo(() => {
    const set = new Set<number>();
    for (const b of bookmarks) {
      if (b.revision_id !== body.revision_id) continue;
      let lo = 0,
        hi = ps.length - 1,
        found = -1;
      while (lo <= hi) {
        const mid = (lo + hi) >> 1;
        if (ps[mid].start <= b.char_offset) {
          found = mid;
          lo = mid + 1;
        } else {
          hi = mid - 1;
        }
      }
      if (found >= 0) set.add(ps[found].start);
    }
    return set;
  }, [bookmarks, body.revision_id, ps]);
  const psRef = useRef(ps);
  psRef.current = ps;
  const bookmarkBusyRef = useRef(bookmarkBusy);
  bookmarkBusyRef.current = bookmarkBusy;
  const current = useRef({
    first,
    matching,
    canPlayParagraph,
    followScope,
    visitId: currentVisitId,
    locateReady,
    locateRequest: locateMatchesPage ? locateRequest : null as ReadAlongLocateRequest | null,
    playing: state.phase === "playing",
    tapped,
    hold,
    identity,
    cues,
    locateCues,
    rendition,
    sectionId: section.id,
    wordMode,
    wordParagraphFallback,
  });
  current.current = {
    first,
    matching,
    canPlayParagraph,
    followScope,
    visitId: currentVisitId,
    locateReady,
    locateRequest: locateMatchesPage ? locateRequest : null,
    playing: state.phase === "playing",
    tapped,
    hold,
    identity,
    cues,
    locateCues,
    rendition,
    sectionId: section.id,
    wordMode,
    wordParagraphFallback,
  };
  const cancelLocateFrame = useCallback(() => {
    if (locateFrame.current !== null) cancelAnimationFrame(locateFrame.current);
    locateFrame.current = null;
  }, []);
  const cancelFollowFrame = useCallback(() => {
    explicitFollow.current = null;
    if (followFrame.current !== null) cancelAnimationFrame(followFrame.current);
    followFrame.current = null;
  }, []);
  const cancelFollow = useCallback(() => {
    actionAnchor.current = null;
    pendingFollow.current = null;
    if (previousFollow.current) previousFollow.current.inFlight = false;
    cancelFollowFrame();
  }, [cancelFollowFrame]);
  const verifiedMedia = useCallback(
    (allowPaused = false) => {
      const media = document.querySelector<HTMLAudioElement>(
        "audio:not([data-preview-audio])",
      );
      const live = player.snapshot(),
        c = current.current;
      if (
        !media ||
        media !== player.mediaElement ||
        !(allowPaused ? c.matching || c.locateReady : c.matching) ||
        !c.rendition ||
        live.error ||
        live.rendition?.id !== c.rendition.id ||
        live.queue[live.index]?.id !== section.id ||
        media.dataset.rendition !== c.rendition.id ||
        media.currentSrc !== new URL(c.rendition.file_url, location.href).href ||
        media.error ||
        media.seeking ||
        (!allowPaused &&
          (media.paused || media.ended || transportIntent.current)) ||
        (allowPaused &&
          !["ready", "playing", "paused", "ended"].includes(live.phase))
      )
        return null;
      return media;
    },
    [player, section.id],
  );
  const liveMedia = useCallback(() => verifiedMedia(false), [verifiedMedia]);

  const scroll = useCallback(
    (main: HTMLElement, top: number, smooth = true) => {
      // Reveal, compensation and instant stops are not committed cue motion.
      if (previousFollow.current) previousFollow.current.inFlight = false;
      clearNavigationScroll(current.current.visitId);
      ownScroll.current = true;
      const animate =
        smooth && !matchMedia("(prefers-reduced-motion: reduce)").matches;
      ownedScrollTarget.current = Math.max(
        0,
        Math.min(top, getMaxScroll(main)),
      );
      // Event ownership can outlive physical motion, including clamped or
      // already-aligned commands which never move at all.
      ownSmoothScroll.current =
        animate && Math.abs(getScrollTop(main) - ownedScrollTarget.current) > 1;
      clearTimeout(scrollTimer.current);
      scrollReaderTo(main, top, animate ? "smooth" : "instant");
      scrollTimer.current = setTimeout(() => {
        ownScroll.current = false;
        ownSmoothScroll.current = false;
        if (previousFollow.current) previousFollow.current.inFlight = false;
        settleAction.current();
        settleWordFollow.current();
      }, 1500);
    },
    [],
  );
  const stopOwnedScroll = useCallback(() => {
    // Instant calls have no motion to stop; keep ownership of their queued
    // scroll events so a native seek cannot turn them into reader intent.
    if (!ownScroll.current || !ownSmoothScroll.current) return;
    const main = root.current?.closest<HTMLElement>(".section-main");
    if (!main) return;
    const currentTop = getScrollTop(main);
    if (Math.abs(currentTop - ownedScrollTarget.current) <= 1) {
      ownSmoothScroll.current = false;
      return;
    }
    scroll(main, currentTop, false);
  }, [scroll]);
  const dismiss = useCallback(
    (cancelFollow = false, preserveViewport = true, revealFocus = false) => {
      if (cancelFollow || !preserveViewport) actionAnchor.current = null;
      if (cancelFollow) {
        pendingFollow.current = null;
        explicitFollow.current = null;
        if (followFrame.current !== null)
          cancelAnimationFrame(followFrame.current);
        followFrame.current = null;
      }
      const main = root.current?.closest<HTMLElement>(".section-main"),
        action = row.current;
      if (!main || !action) return;
      const compensate =
        preserveViewport &&
        action.getBoundingClientRect().top < getViewportRect(main).top;
      const after =
        action.nextElementSibling ?? root.current?.nextElementSibling;
      const before = after?.getBoundingClientRect().top;
      const restored = action.contains(document.activeElement) && action.previousElementSibling instanceof HTMLElement ? action.previousElementSibling : null;
      restored?.focus({ preventScroll: true });
      // Remove and compensate before the deferred frame revalidates the clock.
      // Compensation alone must not consume a still-eligible cue.
      flushSync(() => setTapped(null));
      if (compensate && after && before !== undefined)
        scroll(
          main,
          getScrollTop(main) + after.getBoundingClientRect().top - before,
          false,
        );
      if (revealFocus && !current.current.playing && restored?.isConnected && document.activeElement === restored) {
        const viewport = getViewportRect(main), rect = restored.getBoundingClientRect();
        const top = viewport.top + 12;
        const bottom = Math.min(viewport.bottom, document.querySelector(".p0-player")?.getBoundingClientRect().top ?? viewport.bottom) - 12;
        const delta = rect.top < top ? rect.top - top : rect.bottom > bottom ? Math.min(rect.bottom - bottom, rect.top - top) : 0;
        if (delta) scroll(main, getScrollTop(main) + delta, false);
      }
    },
    [scroll],
  );
  const follow = useCallback(
    (
      liveIndex: number,
      center = false,
      options: { allowInactive?: boolean; cues?: Cue[]; wordUnit?: boolean } = {},
    ) => {
      actionAnchor.current = null;
      const main = root.current?.closest<HTMLElement>(".section-main");
      const activeCues = options.cues ?? current.current.cues;
      const p = paragraphElements.current[current.current.first];
      const allowed = options.allowInactive
        ? current.current.matching || current.current.locateReady
        : current.current.matching;
      if (!main || !p || !allowed) return false;
      const v = getViewportRect(main),
        currentTop = getScrollTop(main);
      const useWordUnit = options.wordUnit ?? current.current.wordMode;
      const unit = useWordUnit ? rangeFor.current?.(activeCues[liveIndex]) : null;
      if (useWordUnit && !unit) return false;
      const rect = (unit ?? p).getBoundingClientRect();
      const bottom = Math.min(v.bottom, (document.querySelector('.p0-player')?.getBoundingClientRect().top ?? v.bottom) - 12);
      const height = Math.max(0, bottom - v.top);
      if (unit && !center && rect.top >= v.top + height * .3 && rect.bottom <= v.top + height * .7) return true;
      const top = unit
        ? currentTop + rect.top + rect.height / 2 - v.top - height / 2
        : currentTop + rect.top - v.top - height * 0.28;
      const distance = Math.abs(
        currentTop - Math.max(0, Math.min(top, getMaxScroll(main))),
      );
      if (unit && distance <= 1) return true;
      if (unit && ownScroll.current && ownSmoothScroll.current && !center) {
        pendingFollow.current = `${current.current.identity}:${liveIndex}`;
        return true;
      }
      scroll(main, top);
      if (current.current.matching) {
        previousFollow.current = {
          identity: current.current.identity,
          index: liveIndex,
          active: true,
          // A rounded/clamped no-op smooth command has no physical motion. It may
          // emit no scroll events, so do not wait for the ownership fallback timer.
          inFlight: ownSmoothScroll.current && distance > 1,
        };
      }
      return true;
    },
    [scroll],
  );

  useEffect(() => {
    if (!wordMode || !matching) return;
    let frame = 0, last = -2, lastParagraph = -1;
    const setParagraph = (nextParagraph: number) => {
      if (nextParagraph === lastParagraph) return;
      if (lastParagraph >= 0) paragraphElements.current[lastParagraph]?.removeAttribute("data-rl-current");
      if (nextParagraph >= 0) paragraphElements.current[nextParagraph]?.setAttribute("data-rl-current", "true");
      lastParagraph = nextParagraph;
    };
    const paint = () => {
      frame = requestAnimationFrame(paint);
      const c = current.current, media = player.mediaElement, live = player.snapshot();
      if (!c.matching || !c.wordMode || !media || live.error || live.rendition?.id !== c.rendition?.id ||
          live.queue[live.index]?.id !== c.sectionId || media.dataset.rendition !== c.rendition?.id ||
          media.currentSrc !== new URL(c.rendition!.file_url, location.href).href || media.error || media.seeking) {
        CSS.highlights.delete('taleshelf-current');
        setParagraph(-1);
        last = -2;
        return;
      }
      const next = cueAt(c.cues, media.currentTime * 1000);
      if (next === last) return;
      const range = next >= 0 ? rangeFor.current?.(c.cues[next]) : null;
      CSS.highlights.delete('taleshelf-current');
      if (range) CSS.highlights.set('taleshelf-current', new Highlight(range));
      last = next;
      const owner = range && next >= 0 ? paragraphAt(psRef.current, c.cues[next].start_char) : -1;
      c.first = owner;
      setParagraph(owner);
      if (!media.paused && !media.ended) scheduleFollow();
    };
    paint();
    // Range objects retain live text-node anchors across font/width changes;
    // geometry is read fresh when following, never cached in pixels.
    const invalidate = () => { last = -2; previousFollow.current = null; scheduleFollow(); };
    const observer = new ResizeObserver(invalidate);
    if (root.current) observer.observe(root.current);
    document.fonts.addEventListener('loadingdone', invalidate);
    window.addEventListener('taleshelf:dock-clearance-after', invalidate);
    window.visualViewport?.addEventListener('resize', invalidate);
    window.visualViewport?.addEventListener('scroll', invalidate);
    return () => {
      cancelAnimationFrame(frame); observer.disconnect();
      document.fonts.removeEventListener('loadingdone', invalidate);
      window.removeEventListener('taleshelf:dock-clearance-after', invalidate);
      window.visualViewport?.removeEventListener('resize', invalidate);
      window.visualViewport?.removeEventListener('scroll', invalidate);
      setParagraph(-1);
      CSS.highlights.delete('taleshelf-current');
    };
  }, [wordMode, matching, cues, player]);

  settleAction.current = () => {
    // A touch can dismiss on pointerdown before its first native touchmove.
    // Its release reconciles a tap; movement explicitly cancels the anchor.
    if (readerTouch.current) return;
    const anchor = actionAnchor.current;
    actionAnchor.current = null;
    const main = getMain(),
      action = row.current,
      c = current.current;
    if (
      !anchor ||
      !main ||
      anchor.identity !== c.identity ||
      c.hold ||
      !liveMedia()
    )
      return;
    // A direct close can beat the last compositor update too. Releasing the
    // cue before this boundary can make the browser discard its replacement.
    if (c.tapped === null) {
      scheduleFollow();
      return;
    }
    if (!action?.isConnected) return;
    const r = action.getBoundingClientRect(),
      v = getViewportRect(main),
      bottom = Math.min(
        v.bottom,
        document.querySelector(".p0-player")?.getBoundingClientRect().top ??
          v.bottom,
      );
    // Restore once, after the compositor has settled, and only when it clipped
    // the action. The saved offset includes any intentional bottom reveal.
    if (r.top < v.top || r.bottom > bottom)
      scroll(main, anchor.top, false);
  };

  const focusRoute = useRef(section.id);
  useLayoutEffect(() => {
    // In-place invalidation can remove a focused pill while the reader survives.
    // A real route change owns its own focus; never focus the outgoing reader.
    if (
      !canPlayParagraph &&
      focusRoute.current === section.id &&
      row.current?.contains(document.activeElement)
    ) {
      const target = row.current.previousElementSibling;
      (target instanceof HTMLElement &&
      target.isConnected &&
      target.hasAttribute("tabindex")
        ? target
        : root.current
      )?.focus({ preventScroll: true });
    }
    focusRoute.current = section.id;
  }, [canPlayParagraph, identity, section.id]);
  useEffect(() => {
    cancelFollow();
    setHoldIdentity(null);
    setTapped(null);
    setRoving(0);
    announce("");
  }, [identity, enabled, suspended, cancelFollow]);
  useEffect(() => {
    if (!followScope || state.phase !== "playing") setHoldIdentity(null);
    if (!canPlayParagraph) setTapped(null);
  }, [followScope, canPlayParagraph, state.phase]);
  useLayoutEffect(() => {
    if (matching && state.phase === "playing") return;
    actionAnchor.current = null;
    stopOwnedScroll();
  }, [matching, state.phase, stopOwnedScroll]);
  const scheduleFollow = useCallback(() => {
    if (followFrame.current !== null || current.current.locateReady) return;
    followFrame.current = requestAnimationFrame(() => {
      followFrame.current = null;
      const c = current.current,
        media = liveMedia();
      // Scroll events from a previous keyboard/scroll gesture can still be
      // queued when transport activation resumes playback. This frame settles
      // that intent; fresh user input cancels it explicitly.
      transportScroll.current = false;
      if (!media || c.hold || readerTouch.current || c.locateReady) return;
      const liveIndex = cueAt(c.cues, media.currentTime * 1000);
      const key = `${c.identity}:${liveIndex}`,
        previous = previousFollow.current;
      const changed =
        previous?.identity !== c.identity || previous.index !== liveIndex;
      previousFollow.current = {
        identity: c.identity,
        index: liveIndex,
        active: true,
        // Physical motion belongs to the source, not to one sampled word.
        inFlight: previous?.identity === c.identity && !!previous.inFlight && ownScroll.current && ownSmoothScroll.current,
      };
      if (liveIndex < 0) {
        cancelFollow();
        return;
      }
      if (c.tapped !== null) {
        if (changed && previous?.identity === c.identity && previous.index >= 0)
          pendingFollow.current = key;
        return;
      }
      // The row may have closed before its interrupted native scroll stopped.
      // Its existing ownership boundary releases this same deferred cue once.
      if (actionAnchor.current) {
        pendingFollow.current = key;
        return;
      }
      const wanted =
        changed ||
        pendingFollow.current === key ||
        explicitFollow.current === key ||
        !previous?.active;
      pendingFollow.current = null;
      explicitFollow.current = null;
      if (!wanted) return;
      c.first =
        c.wordMode || c.wordParagraphFallback
          ? paragraphAt(psRef.current, c.cues[liveIndex].start_char)
          : ps.findIndex((p) => overlaps(c.cues[liveIndex], p.start, p.text));
      // Commit only against the same native clock/source, never a sampled store cue.
      if (
        liveMedia() === media &&
        cueAt(c.cues, media.currentTime * 1000) === liveIndex
      )
        follow(liveIndex);
    });
  }, [liveMedia, follow, cancelFollow, body.text]);
  settleWordFollow.current = () => {
    if (current.current.wordMode && pendingFollow.current && current.current.tapped === null) scheduleFollow();
  };
  useEffect(() => {
    if (!matching || state.phase !== "playing" || hold) {
      cancelFollow();
      if (previousFollow.current) previousFollow.current.active = false;
    } else scheduleFollow();
  }, [
    identity,
    matching,
    index,
    first,
    state.phase,
    hold,
    tapped,
    scheduleFollow,
    cancelFollow,
  ]);
  useEffect(() => {
    const media = document.querySelector<HTMLAudioElement>(
      "audio:not([data-preview-audio])",
    );
    const seeking = () => {
      actionAnchor.current = null;
      stopOwnedScroll();
      pendingFollow.current = null;
      if (followFrame.current !== null)
        cancelAnimationFrame(followFrame.current);
      followFrame.current = null;
      // A seek while the pill is open is not natural block advancement.
      // Remember its new cue so dismissing a same-block seek cannot fake follow.
      previousFollow.current =
        current.current.tapped === null
          ? null
          : {
              identity: current.current.identity,
              index: cueAt(
                current.current.cues,
                (media?.currentTime ?? -1) * 1000,
              ),
              active: current.current.playing && !current.current.hold,
              inFlight: false,
            };
    };
    const stopped = () => {
      stopOwnedScroll();
      cancelFollow();
      if (transportRelease.current !== null)
        cancelAnimationFrame(transportRelease.current);
      transportRelease.current = null;
      transportIntent.current = false;
      transportScroll.current = false;
      if (previousFollow.current) previousFollow.current.active = false;
    };
    const transport = (e: Event) => {
      if (
        !(e.target instanceof Element) ||
        !e.target.closest(".player-transport,.player-timeline")
      )
        return;
      transportIntent.current = true;
      transportScroll.current = true;
      if (transportRelease.current !== null)
        cancelAnimationFrame(transportRelease.current);
      transportRelease.current = null;
      // Capture blocks new follows but is not a native pause or seek. Keep both
      // deferred cues and motion already committed by the scheduler; only an
      // actual transport action (or reader intent) stops that motion.
      cancelFollowFrame();
    };
    const release = () => {
      const active = transportIntent.current;
      if (transportRelease.current !== null)
        cancelAnimationFrame(transportRelease.current);
      transportRelease.current = null;
      transportIntent.current = false;
      if (active) scheduleFollow();
    };
    const pointerup = () => {
      if (!transportIntent.current || transportRelease.current !== null) return;
      // Native click activation follows pointerup in this task. Reconcile in a
      // cancelable frame after it, also terminating drags that produce no click.
      transportRelease.current = requestAnimationFrame(release);
    };
    media?.addEventListener("seeking", seeking);
    media?.addEventListener("seeked", scheduleFollow);
    media?.addEventListener("timeupdate", scheduleFollow);
    media?.addEventListener("playing", scheduleFollow);
    for (const name of ["pause", "emptied", "error", "ended"])
      media?.addEventListener(name, stopped);
    document.addEventListener("pointerdown", transport, true);
    document.addEventListener("keydown", transport, true);
    document.addEventListener("click", release, true);
    window.addEventListener("pointerup", pointerup, true);
    window.addEventListener("blur", release);
    document.addEventListener("pointercancel", release);
    document.addEventListener("keyup", release);
    return () => {
      media?.removeEventListener("seeking", seeking);
      media?.removeEventListener("seeked", scheduleFollow);
      media?.removeEventListener("timeupdate", scheduleFollow);
      media?.removeEventListener("playing", scheduleFollow);
      for (const name of ["pause", "emptied", "error", "ended"])
        media?.removeEventListener(name, stopped);
      document.removeEventListener("pointerdown", transport, true);
      document.removeEventListener("keydown", transport, true);
      document.removeEventListener("click", release, true);
      window.removeEventListener("pointerup", pointerup, true);
      window.removeEventListener("blur", release);
      document.removeEventListener("pointercancel", release);
      document.removeEventListener("keyup", release);
      cancelFollow();
      if (transportRelease.current !== null)
        cancelAnimationFrame(transportRelease.current);
      transportRelease.current = null;
      transportIntent.current = false;
      transportScroll.current = false;
      previousFollow.current = null;
    };
  }, [identity, scheduleFollow, cancelFollow, cancelFollowFrame, stopOwnedScroll]);
  useEffect(() => {
    const main = getMain();
    if (!main) return;
    const elementScroll = isElementScroll(main);
    const scrollTarget = getScrollTarget(main)!;
    const inputTarget: HTMLElement | Document = elementScroll ? main : document;
    let layoutBefore: number | null = null, layoutClamp: number | null = null;
    const beforeClearance = () => { layoutBefore = getScrollTop(main); };
    const afterClearance = () => {
      if (layoutBefore === null) return;
      const target = Math.min(layoutBefore, getMaxScroll(main));
      // Own only the exact native clamp caused by this padding reduction.
      // Actual reader input below revokes it before its scroll can arrive.
      layoutClamp = target < layoutBefore - 0.5 ? target : null;
      layoutBefore = null;
    };
    const manual = (e?: Event) => {
      if (
        !elementScroll &&
        e?.target instanceof Element &&
        e.target.closest(".p0-player,dialog,.p0-header")
      )
        return;
      layoutClamp = null;
      clearNavigationScroll(current.current.visitId);
      if (current.current.locateRequest) {
        cancelLocateFrame();
        clearReadAlongLocate(current.current.locateRequest.id);
      }
      const activating = explicitFollow.current !== null;
      transportScroll.current = false;
      cancelFollow();
      // Native gestures need no scroll write. Only interrupt motion that this
      // reader actually started, once, before relinquishing ownership.
      stopOwnedScroll();
      ownScroll.current = false;
      ownSmoothScroll.current = false;
      clearTimeout(scrollTimer.current);
      if (current.current.followScope && (current.current.playing || activating)) {
        current.current.hold = true;
        setHoldIdentity(current.current.identity);
      }
    };
    const key = (e: KeyboardEvent) => {
      if (
        e.defaultPrevented ||
        (e.target as Element).closest(
          'input,textarea,select,[role="slider"]',
        ) ||
        (e.key === " " && (e.target as Element).closest("button")) ||
        (!elementScroll &&
          (e.target as Element).closest?.("dialog[open],.p0-player"))
      )
        return;
      if (
        [
          "PageUp",
          "PageDown",
          "Home",
          "End",
          "ArrowUp",
          "ArrowDown",
          " ",
        ].includes(e.key)
      )
        manual();
    };
    const bookmarkJump = (e: Event) => {
      manual();
      dismiss(true, false);
      const offset = (e as CustomEvent<number>).detail;
      const index = psRef.current.reduce(
        (n, p, i) => (p.start <= offset ? i : n),
        0,
      );
      setRoving(index);
      setActiveParagraph(psRef.current[index].start);
    };
    const pointer = (e: PointerEvent) => {
      if (e.pointerType === "touch") {
        if (
          !elementScroll &&
          (e.target as Element | null)?.closest(".p0-player,dialog,.p0-header")
        )
          return;
        readerTouch.current = true;
        cancelFollowFrame();
        return;
      }
      if (
        e.target === main ||
        (!elementScroll &&
          (e.target === document.documentElement || e.target === document.body))
      )
        manual();
    };
    const releaseTouch = (e: TouchEvent) => {
      if (!readerTouch.current || e.touches.length) return;
      readerTouch.current = false;
      if (!ownScroll.current) settleAction.current();
      scheduleFollow();
    };
    const onScroll = () => {
      if (main.dataset.reflow) return;
      const currentTop = getScrollTop(main);
      if (layoutClamp !== null) {
        const target = layoutClamp; layoutClamp = null;
        if (Math.abs(currentTop - target) <= 1) return;
      }
      if (
        !ownScroll.current &&
        consumeNavigationScroll(current.current.visitId, elementScroll, currentTop)
      )
        return;
      // Smooth scrolling can last longer than a fixed animation deadline for a
      // large chunk jump. Keep ownership until its scroll events have settled.
      if (ownScroll.current) {
        if (Math.abs(currentTop - ownedScrollTarget.current) <= 1) {
          ownSmoothScroll.current = false;
        }
        clearTimeout(scrollTimer.current);
        scrollTimer.current = setTimeout(() => {
          ownScroll.current = false;
          ownSmoothScroll.current = false;
          if (previousFollow.current) previousFollow.current.inFlight = false;
          settleAction.current();
          settleWordFollow.current();
        }, ownSmoothScroll.current ? 350 : 150);
      }
      if (row.current) {
        const r = row.current.getBoundingClientRect(),
          v = getViewportRect(main);
        if (!actionAnchor.current && (r.bottom <= v.top || r.top >= v.bottom))
          dismiss(true);
      }
      // Scrollbar/assistive scrolls also count. Own reveal/follow/compensation,
      // layout adjustments and navigation resets do not.
      if (!ownScroll.current && !transportScroll.current) {
        const activating = explicitFollow.current !== null;
        pendingFollow.current = null;
        if (current.current.locateRequest) {
          cancelLocateFrame();
          clearReadAlongLocate(current.current.locateRequest.id);
        }
        if (current.current.followScope && (current.current.playing || activating)) {
          cancelFollow();
          current.current.hold = true;
          setHoldIdentity(current.current.identity);
        }
      }
    };
    inputTarget.addEventListener("wheel", manual, { passive: true });
    window.addEventListener("taleshelf:dock-clearance-before", beforeClearance);
    window.addEventListener("taleshelf:dock-clearance-after", afterClearance);
    main.addEventListener("taleshelf:bookmark-jump", bookmarkJump);
    inputTarget.addEventListener("touchmove", manual, { passive: true });
    inputTarget.addEventListener("pointerdown", pointer as EventListener);
    inputTarget.addEventListener("keydown", key as EventListener);
    scrollTarget.addEventListener("scroll", onScroll, { passive: true });
    window.addEventListener("touchend", releaseTouch);
    window.addEventListener("touchcancel", releaseTouch);
    return () => {
      readerTouch.current = false;
      actionAnchor.current = null;
      if (ownScroll.current)
        scrollReaderTo(main, getScrollTop(main), "instant");
      ownScroll.current = false;
      ownSmoothScroll.current = false;
      inputTarget.removeEventListener("wheel", manual);
      window.removeEventListener("taleshelf:dock-clearance-before", beforeClearance);
      window.removeEventListener("taleshelf:dock-clearance-after", afterClearance);
      main.removeEventListener("taleshelf:bookmark-jump", bookmarkJump);
      inputTarget.removeEventListener("touchmove", manual);
      inputTarget.removeEventListener("pointerdown", pointer as EventListener);
      inputTarget.removeEventListener("keydown", key as EventListener);
      scrollTarget.removeEventListener("scroll", onScroll);
      window.removeEventListener("touchend", releaseTouch);
      window.removeEventListener("touchcancel", releaseTouch);
      clearTimeout(scrollTimer.current);
    };
  }, [identity, mobileLayout, dismiss, cancelFollow, cancelFollowFrame, cancelLocateFrame, scheduleFollow, stopOwnedScroll]);
  useEffect(() => {
    if (!locateRequest) return;
    if (locateRequest.visitId !== currentVisitId) {
      clearReadAlongLocate(locateRequest.id);
      return;
    }
    if (locateRequest.sectionId !== section.id || !snapshotMatchesRoute) return;
    transportScroll.current = false;
    const degrade = () => {
      cancelLocateFrame();
      clearReadAlongLocate(locateRequest.id);
      if (locateRequest.crossPage && !document.querySelector("dialog[open]")) {
        document.getElementById("main")?.focus({ preventScroll: true });
      }
    };
    if (!locateIdentityMatches) {
      degrade();
      return;
    }
    if (!audio) {
      if (audioError) degrade();
      return;
    }
    if (!audioIncludesPlayer) {
      degrade();
      return;
    }
    if (!locateReady) {
      if (error || value !== null) degrade();
      return;
    }
    if (current.current.tapped !== null) dismiss(true, false);
    if (current.current.hold) {
      current.current.hold = false;
      setHoldIdentity(null);
    }
    cancelFollowFrame();
    cancelLocateFrame();
    const requestId = locateRequest.id;
    const visitId = locateRequest.visitId;
    const crossPage = locateRequest.crossPage;
    const run = (attempt: number) => {
      locateFrame.current = null;
      const activeReq = currentReadAlongLocate();
      if (!activeReq || activeReq.id !== requestId || navigationVisit().id !== visitId) return;
      if (document.querySelector("dialog[open]")) {
        if (attempt < 2) {
          locateFrame.current = requestAnimationFrame(() => run(attempt + 1));
          return;
        }
        clearReadAlongLocate(requestId);
        return;
      }
      const c = current.current;
      const media = verifiedMedia(true);
      if (
        c.sectionId !== section.id ||
        c.identity !== identity ||
        !c.locateReady ||
        !media
      ) {
        clearReadAlongLocate(requestId);
        if (crossPage && !document.querySelector("dialog[open]")) {
          document.getElementById("main")?.focus({ preventScroll: true });
        }
        return;
      }
      const liveCues = c.locateCues;
      let liveCue = cueAt(liveCues, media.currentTime * 1000);
      const ownerFor = (cueIndex: number) =>
        cueIndex < 0
          ? -1
          : c.wordMode || c.wordParagraphFallback
            ? paragraphAt(psRef.current, liveCues[cueIndex].start_char)
            : psRef.current.findIndex((p) => overlaps(liveCues[cueIndex], p.start, p.text));
      let target = ownerFor(liveCue);
      if (liveCue < 0 || target < 0 || !paragraph(target)) {
        clearReadAlongLocate(requestId);
        if (crossPage && !document.querySelector("dialog[open]")) {
          document.getElementById("main")?.focus({ preventScroll: true });
        }
        return;
      }
      pendingFollow.current = null;
      c.first = target;
      if (c.matching) setRoving(target);
      paragraph(target)!.focus({ preventScroll: true });
      if (verifiedMedia(true) !== media || current.current.locateCues !== liveCues) {
        clearReadAlongLocate(requestId);
        return;
      }
      liveCue = cueAt(liveCues, media.currentTime * 1000);
      target = ownerFor(liveCue);
      if (liveCue < 0 || target < 0 || !paragraph(target)) {
        clearReadAlongLocate(requestId);
        return;
      }
      if (target !== c.first) {
        c.first = target;
        if (c.matching) setRoving(target);
        paragraph(target)!.focus({ preventScroll: true });
        if (verifiedMedia(true) !== media || current.current.locateCues !== liveCues) {
          clearReadAlongLocate(requestId);
          return;
        }
      }
      const useWordUnit =
        (c.wordMode || c.wordParagraphFallback) &&
        !!rangeFor.current?.(liveCues[liveCue]);
      const scrolled = follow(liveCue, true, {
        allowInactive: true,
        cues: liveCues,
        wordUnit: useWordUnit,
      });
      clearReadAlongLocate(requestId);
      if (scrolled) announce("已回到朗读位置");
    };
    locateFrame.current = requestAnimationFrame(() => run(0));
    return cancelLocateFrame;
  }, [
    locateRequest,
    currentVisitId,
    section.id,
    identity,
    snapshotMatchesRoute,
    locateIdentityMatches,
    audio,
    audioError,
    audioIncludesPlayer,
    locateReady,
    error,
    value,
    dismiss,
    cancelFollowFrame,
    cancelLocateFrame,
    verifiedMedia,
    follow,
  ]);
  // Factory warning ranges locate frozen-revision text directly, without
  // requesting or fabricating word-level alignment. Zero-length warnings still
  // scroll to their owning paragraph and highlight only when a range exists.
  useEffect(() => {
    if (!warningRequest) return;
    if (warningRequest.visitId !== currentVisitId) {
      cancelWarningLocate(warningRequest.id);
      return;
    }
    if (
      warningRequest.sectionId !== section.id ||
      warningRequest.revisionId !== body.revision_id ||
      !snapshotMatchesRoute ||
      suspended
    )
      return;
    let frame = 0,
      attempts = 0,
      cancelled = false;
    const clearPaint = () => {
      if (typeof CSS !== "undefined" && CSS.highlights)
        CSS.highlights.delete("taleshelf-warning");
      for (const p of paragraphElements.current)
        p.removeAttribute("data-warning-highlight");
    };
    const run = () => {
      frame = 0;
      const active = currentWarningLocate();
      if (!active || active.id !== warningRequest.id || cancelled) return;
      if (document.querySelector("dialog[open]")) {
        if (attempts++ < 30) {
          frame = requestAnimationFrame(run);
          return;
        }
        announce("弹层尚未关闭，暂时无法定位警告位置。请关闭弹层后重试。");
        cancelWarningLocate(active.id);
        return;
      }
      if (!root.current || !paragraphElements.current.length) {
        if (attempts++ < 30) {
          frame = requestAnimationFrame(run);
          return;
        }
        announce("原文还在加载，暂时无法定位警告位置。请稍后重试。");
        cancelWarningLocate(active.id);
        return;
      }
      const list = psRef.current;
      const index = Math.max(0, Math.min(list.length - 1, paragraphAt(list, active.startChar)));
      const target = paragraph(index);
      if (!target) {
        cancelWarningLocate(active.id);
        return;
      }
      clearPaint();
      let range: Range | null = null;
      if (active.endChar > active.startChar) {
        const last = textIndex.codepointToUtf16.length - 1;
        const startU = textIndex.codepointToUtf16[Math.min(Math.max(0, active.startChar), last)];
        const endU = textIndex.codepointToUtf16[Math.min(Math.max(0, active.endChar), last)];
        const cue: Cue = {
          start_char: active.startChar,
          end_char: active.endChar,
          start_ms: 0,
          end_ms: 0,
          range: [startU, endU],
          word: false,
        };
        const builder = rangeFor.current ?? (root.current ? textNodeIndex(root.current, textIndex) : null);
        range = builder ? builder(cue) : null;
        if (range && typeof CSS !== "undefined" && CSS.highlights && typeof Highlight !== "undefined")
          CSS.highlights.set("taleshelf-warning", new Highlight(range));
      }
      target.setAttribute("data-warning-highlight", "true");
      setRoving(index);
      setActiveParagraph(list[index]?.start ?? 0);
      // A warning locate is explicit reader navigation. Hold follow before
      // focusing or scrolling so a later cue/follow effect cannot yank the
      // viewport away from the warning text.
      const currentReader = current.current;
      if (currentReader.followScope) {
        cancelFollow();
        currentReader.hold = true;
        setHoldIdentity(currentReader.identity);
      }
      const main = getMain();
      // Focus before the explicit scroll: even a browser that scrolls on
      // focus must not override the warning's own line-aligned position.
      target.focus({ preventScroll: true });
      if (main) {
        const view = getViewportRect(main);
        const rect = firstTextLineRect(range) ?? target.getBoundingClientRect();
        const currentTop = getScrollTop(main);
        const bottom = Math.min(
          view.bottom,
          (document.querySelector(".p0-player")?.getBoundingClientRect().top ?? view.bottom) - 12,
        );
        const height = Math.max(0, bottom - view.top);
        if (rect.top < view.top || rect.bottom > bottom) {
          const top = currentTop + rect.top - view.top - Math.max(0, (height - rect.height) / 2);
          const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
          scrollReaderTo(main, Math.max(0, Math.min(top, getMaxScroll(main))), reduce ? "instant" : "smooth");
        }
      }
      announce("已定位到警告对应的原文位置");
      clearWarningLocate(active.id);
    };
    frame = requestAnimationFrame(run);
    return () => {
      cancelled = true;
      cancelAnimationFrame(frame);
    };
  }, [
    warningRequest,
    currentVisitId,
    section.id,
    body.revision_id,
    snapshotMatchesRoute,
    suspended,
    textIndex,
    ps,
    setRoving,
    setActiveParagraph,
    cancelFollow,
  ]);
  useEffect(
    () => () => {
      if (typeof CSS !== "undefined" && CSS.highlights)
        CSS.highlights.delete("taleshelf-warning");
      for (const p of paragraphElements.current)
        p.removeAttribute("data-warning-highlight");
      clearWarningLocateFailure();
    },
    [],
  );
  useEffect(() => {
    if (wordMode || !hold || !matching || state.phase !== "playing" || tapped !== null)
      return;
    let since = 0;
    const timer = setInterval(() => {
      const main = getMain(),
        p = paragraph(current.current.first);
      if (!main || !p) return;
      const v = getViewportRect(main),
        r = p.getBoundingClientRect(),
        dock = document.querySelector(".p0-player")?.getBoundingClientRect();
      if (r.top >= v.top && r.top < Math.min(v.bottom, dock?.top ?? v.bottom)) {
        since ||= Date.now();
        if (!wordMode && Date.now() - since >= 3000) setHoldIdentity(null);
      } else since = 0;
    }, 100);
    return () => clearInterval(timer);
  }, [hold, matching, state.phase, tapped, wordMode]);
  const rejoinRoute = useRef(section.id);
  useLayoutEffect(() => {
    const rejoin =
      hold && matching && first >= 0 && state.phase === "playing"
        ? () => {
            // Re-read the native clock: the published control can outlive a cue
            // between timeupdate/render and the click (or even during focus).
            const media = liveMedia();
            const liveCues = current.current.cues;
            const liveCue = cueAt(liveCues, (media?.currentTime ?? -1) * 1000);
            const target =
              liveCue < 0
                ? -1
                : current.current.wordMode || current.current.wordParagraphFallback
                  ? paragraphAt(psRef.current, liveCues[liveCue].start_char)
                  : ps.findIndex((p) => overlaps(liveCues[liveCue], p.start, p.text));
            if (current.current.sectionId !== section.id) return;
            if (
              current.current.identity !== identity ||
              !current.current.matching ||
              !current.current.playing ||
              !media ||
              media.paused ||
              !!media.error ||
              !current.current.hold ||
              target < 0 ||
              !paragraph(target)
            ) {
              root.current?.focus({ preventScroll: true });
              return;
            }
            pendingFollow.current = null;
            current.current.first = target;
            paragraph(target)!.focus({ preventScroll: true });
            if (
              liveMedia() !== media ||
              current.current.cues !== liveCues
            ) {
              root.current?.focus({ preventScroll: true });
              return;
            }
            let commitCue = cueAt(liveCues, media.currentTime * 1000);
            if (current.current.wordMode) {
              // Native playback can cross a word boundary while focus runs.
              // Adopt its latest word under the same source and generation;
              // ordinary clock movement must not consume an explicit click.
              if (commitCue < 0) return;
              const owner = paragraphAt(psRef.current, liveCues[commitCue].start_char);
              if (owner !== target) paragraph(owner)?.focus({preventScroll:true});
              if (liveMedia() !== media || current.current.cues !== liveCues) return;
              commitCue = cueAt(liveCues, media.currentTime * 1000);
              if (commitCue < 0) return;
              current.current.first = paragraphAt(psRef.current, liveCues[commitCue].start_char);
            } else if (commitCue !== liveCue) {
              root.current?.focus({preventScroll:true});
              return;
            }
            if (current.current.wordMode) {
              // Removing the Rejoin row changes the readable dock edge. Center
              // in the next committed layout, not against the disappearing row.
              setHoldIdentity(null);
              current.current.hold = false;
              cancelFollowFrame();
              explicitFollow.current = `${identity}:rejoin`;
              followFrame.current = requestAnimationFrame(() => {
                followFrame.current = null; explicitFollow.current = null;
                const c = current.current, sameMedia = liveMedia();
                if (c.identity !== identity || !sameMedia || sameMedia !== media || c.hold) return;
                const latest = c.cues;
                let index = cueAt(latest, media.currentTime * 1000);
                if (index < 0) return;
                c.first = paragraphAt(psRef.current, latest[index].start_char);
                paragraph(c.first)?.focus({preventScroll:true});
                if (liveMedia() !== media || current.current.cues !== latest) return;
                index = cueAt(latest, media.currentTime * 1000);
                if (index < 0) return;
                c.first = paragraphAt(psRef.current, latest[index].start_char);
                if (follow(index, true)) announce('已回到朗读位置');
              });
              return;
            }
            if (!follow(commitCue, true)) return;
            current.current.hold = false;
            setHoldIdentity(null);
            announce("已回到朗读位置");
          }
        : null;
    if (
      !rejoin &&
      rejoinRoute.current === section.id &&
      document.activeElement?.matches(".rl-rejoin")
    )
      root.current?.focus({ preventScroll: true });
    rejoinRoute.current = section.id;
    window.dispatchEvent(
      new CustomEvent("taleshelf:read-along-rejoin", { detail: rejoin }),
    );
    return () => {
      window.dispatchEvent(
        new CustomEvent("taleshelf:read-along-rejoin", { detail: null }),
      );
    };
  }, [hold, matching, first, state.phase, follow, liveMedia]);
  useLayoutEffect(() => {
    if (tapped === null || !row.current) return;
    const main = getMain();
    if (!main) return;
    const v = getViewportRect(main),
      r = row.current.getBoundingClientRect(),
      dock = document.querySelector(".p0-player")?.getBoundingClientRect();
    const reveal = r.bottom - Math.min(v.bottom, dock?.top ?? v.bottom) + 12;
    if (reveal > 0 && tappedAt.current - reveal >= v.top + 24)
      scroll(main, getScrollTop(main) + reveal, false);
    if (actionAnchor.current) actionAnchor.current.top = getScrollTop(main);
  }, [tapped, scroll]);
  useEffect(() => {
    if (tapped === null) return;
    const action = row.current;
    const pill = action?.querySelector(".rl-pill");
    const arm = () => {
      clearTimeout(expiry.current);
      if (!action || row.current !== action) return;
      if (
        row.current?.querySelector(".rl-pill")?.matches(":hover") ||
        row.current?.contains(document.activeElement)
      )
        return;
      expiry.current = setTimeout(() => {
        dismiss();
      }, 4000);
    };
    const protect = () => clearTimeout(expiry.current);
    const release = () => queueMicrotask(arm);
    pill?.addEventListener("mouseenter", protect);
    pill?.addEventListener("mouseleave", release);
    action?.addEventListener("focusin", protect);
    action?.addEventListener("focusout", release);
    const escape = (e: KeyboardEvent) => {
      if (e.key === "Escape") dismiss(false, true, true);
    };
    const outside = (e: PointerEvent) => {
      if (
        !row.current?.contains(e.target as Node) &&
        !paragraph(tapped)?.contains(e.target as Node)
      )
        dismiss();
    };
    arm();
    document.addEventListener("keydown", escape);
    document.addEventListener("pointerdown", outside);
    return () => {
      clearTimeout(expiry.current);
      pill?.removeEventListener("mouseenter", protect);
      pill?.removeEventListener("mouseleave", release);
      action?.removeEventListener("focusin", protect);
      action?.removeEventListener("focusout", release);
      document.removeEventListener("keydown", escape);
      document.removeEventListener("pointerdown", outside);
    };
  }, [tapped, dismiss]);

  function seek(i: number) {
    const target = ps[i],
      k = paragraphCue(cues, target.start, target.text);
    if (k < 0 || !canPlayParagraph) return;
    dismiss(true, false);
    if (matching) {
      explicitFollow.current = `${identity}:${k}`;
      player.seek(cues[k].start_ms / 1000);
    }
    const destination =
      wordMode || wordParagraphFallback
        ? paragraphAt(ps, cues[k].start_char)
        : ps.findIndex((p) => overlaps(cues[k], p.start, p.text));
    setRoving(destination);
    paragraph(destination)?.focus({ preventScroll: true });
    current.current.hold = false;
    setHoldIdentity(null);
    announce(wordMode || wordParagraphFallback ? "从这一段播放" : `从第 ${k + 1} 块开头播放`);
    if (otherSection) {
      void player.startFromCue(section.book_id, section.id, timingRendition, cues[k].start_ms);
      return;
    }
    // Explicit paragraph activation starts playback; toggling follow alone never does.
    void player.play();
    // A seek can stay in the same chunk, so block-change effects alone would
    // leave an explicitly activated paragraph away from the comfortable area.
    scheduleFollow();
  }
  const seekRef = useRef(seek);
  seekRef.current = seek;
  const handleParagraphPointerDown = useCallback(
    (e: ReactPointerEvent<HTMLParagraphElement>, start: number) => {
      if (!(e.target as Element).closest("button")) {
        pointerSelection.current = !!window.getSelection()?.toString();
        pointerFocus.current = document.activeElement as HTMLElement;
        // A touch may become a native scroll or text selection.
        // Commit its paragraph only after the browser emits a tap.
        if (e.pointerType !== "touch") setActiveParagraph(start);
      }
    },
    [setActiveParagraph],
  );
  const handleParagraphClick = useCallback(
    (
      e: ReactMouseEvent<HTMLParagraphElement>,
      i: number,
      start: number,
      text: string,
    ) => {
      if (!(e.target as Element).closest("button")) setActiveParagraph(start);
      const c = current.current;
      if (
        c.canPlayParagraph &&
        e.currentTarget.isConnected &&
        e.detail === 1 &&
        !(e.target as Element).closest("button") &&
        !pointerSelection.current &&
        !window.getSelection()?.toString() &&
        paragraphCue(c.cues, start, text) >= 0
      ) {
        if (pointerFocus.current === document.body)
          (document.activeElement as HTMLElement)?.blur();
        else pointerFocus.current?.focus({ preventScroll: true });
        // Focus handlers can pause, seek or replace this reader. Only
        // a still-valid activation may suspend committed cue motion.
        if (!e.currentTarget.isConnected || !current.current.canPlayParagraph || current.current.identity !== c.identity)
          return;
        const media = liveMedia(),
          committed = previousFollow.current;
        if (
          media &&
          !current.current.hold &&
          committed?.identity === c.identity &&
          committed.inFlight &&
          ownScroll.current &&
          ownSmoothScroll.current
        ) {
          const liveIndex = cueAt(c.cues, media.currentTime * 1000);
          stopOwnedScroll();
          const main = getMain();
          if (main)
            actionAnchor.current = {
              identity: c.identity,
              top: getScrollTop(main),
            };
          if (liveIndex >= 0)
            pendingFollow.current = `${c.identity}:${liveIndex}`;
        }
        tappedAt.current = e.clientY;
        setTapped(i);
      }
    },
    [liveMedia, setActiveParagraph, stopOwnedScroll],
  );
  const handleParagraphKeyDown = useCallback(
    (e: ReactKeyboardEvent<HTMLParagraphElement>, i: number) => {
      if (!current.current.canPlayParagraph || e.target !== e.currentTarget) return;
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const next = Math.max(
          0,
          Math.min(psRef.current.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)),
        );
        setRoving(next);
        paragraph(next)?.focus();
      } else if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        seekRef.current(i);
      }
    },
    [],
  );
  const handleBookmarkClick = useCallback(
    (e: ReactMouseEvent<HTMLButtonElement>, start: number) => {
      if (!bookmarkBusyRef.current)
        window.dispatchEvent(
          new CustomEvent("taleshelf:bookmark", {
            detail: { offset: start, source: e.currentTarget },
          }),
        );
    },
    [],
  );
  let label = "跟读已打开",
    text = currentAudio
      ? "开始播放这一节后高亮朗读位置。"
      : "这一节还没有当前正文的音频。";
  let link = null;
  if (rendition && otherSection) {
    label = canPlayParagraph ? "可点选段落播放" : "不显示跟读";
    text = state.phase === "playing" ? `正在播放「${track.title}」。` : `当前音频为「${track.title}」。`;
    if (error) text += error;
    if (state.book)
      link = (
        <a href={sectionUrl(state.book.id, track.chapterId, track.id)}>
          去那一节
        </a>
      );
  } else if (
    rendition &&
    rendition.revision_id !== section.current_revision.id
  ) {
    label = "不显示跟读";
    text = `这段音频对应旧版本正文（第 ${rendition.revision_number} 版），现在是第 ${section.current_revision.number} 版。`;
    if (currentAudio)
      link = (
        <a
          href="#"
          onClick={(e) => {
            e.preventDefault();
            void player.start(section.book_id, section.id, currentAudio.id);
          }}
        >
          改播当前版本
        </a>
      );
  } else if (matching && (cue || wordMode || wordParagraphFallback)) {
    label = (wordMode || wordParagraphFallback) && state.phase === 'ready' ? '已就位，未播放' : ["ready", "paused"].includes(state.phase) ? "播放已暂停" : "跟读中";
    text = wordMode
      ? (state.phase === 'ready' ? `按字定位 · ${state.position > 0 ? sectionPlayLabel({position_ms:state.position*1000,completed:false}) : '从头播放'}` : state.phase === 'paused' ? "按字定位 · 跟读位置停在高亮处" : hold ? "按字定位 · 你在浏览别处，暂停自动跟随" : "按字定位")
      : wordParagraphFallback
        ? (state.phase === 'ready' ? `按段落定位 · ${state.position > 0 ? sectionPlayLabel({position_ms:state.position*1000,completed:false}) : '从头播放'}` : state.phase === 'paused' ? "按段落定位 · 跟读位置停在高亮处" : hold ? "按段落定位 · 你在浏览别处，暂停自动跟随" : "按段落定位")
        : ["ready", "paused"].includes(state.phase)
          ? "跟读位置停在高亮处"
          : hold
            ? "你在浏览别处，暂停自动跟随"
            : cues.length === 1
              ? "按段落块定位　这一节只有 1 块，整节高亮"
              : `按段落块定位　第 ${index + 1} / ${cues.length} 块`;
    if (!wordMode && !wordParagraphFallback && (alignmentStatus === 'queued' || alignmentStatus === 'running' || alignmentStatus === 'failed')) {
      label = alignmentStatus === 'failed' ? (audioIncomplete === 'reject' ? '音频缺字，跟读字幕不可用' : '跟读字幕暂不可用') : '跟读字幕生成中';
      text = `暂按段落块定位，第 ${index + 1} / ${cues.length} 块；音频可正常播放。`;
      // the audio never spoke part of the text; word subtitles were withheld.
      if (alignmentStatus === 'failed' && audioIncomplete === 'reject') text += ' 识别音频缺字，建议重新生成这段音频。';
    }
    if (wordMode && alignmentStatus && alignmentStatus !== 'done')
      text += alignmentStatus === 'failed' ? ' · 本次字幕生成失败，沿用上次字幕。' : ' · 新字幕生成中，沿用上次字幕。';
    if (alignmentStatus === 'done' && audioIncomplete === 'warning')
      text += ' · 音频可能缺字，建议重新生成这段音频。';
  } else if (rendition && track?.id === section.id) {
    text =
      error || (!value ? "正在读取跟读位置…" : "这段音频没有可用的跟读位置。");
  }
  return (
    <>
      {enabled && (
        <p className="rl-status" role="status">
          <span
            className={`p0-chip ${matching && cue && state.phase === "playing" && (wordMode || !['queued','running','failed'].includes(alignmentStatus ?? '')) ? "ok" : ""}`}
          >
            {label}
          </span>
          <span>{text}</span>
          {link}
          {error && <Button onClick={retry}>重试</Button>}
        </p>
      )}
      {warningFailure && <p className="rl-status" role="alert">{warningFailure}</p>}
      <span className="sr" role="status" aria-live="polite">
        <span key={announcement.sequence}>{announcement.message}</span>
      </span>
      <div
        ref={root}
        role="group"
        tabIndex={-1}
        className={`p0-body rl-body ${canPlayParagraph ? "on" : ""} ${["ready", "paused"].includes(state.phase) ? "paused" : ""}`}
        aria-label={
          canPlayParagraph
            ? "正文，跟读已打开。方向键选择段落，Enter 从这里播放"
            : "正文"
        }
      >
        {ps.map((p, i) => (
          <Fragment key={p.start}>
            <ReadingParagraph
              sectionId={section.id}
              revisionId={body.revision_id}
              index={i}
              start={p.start}
              text={p.text}
              isBlock={!!(!wordMode && cue && (wordParagraphFallback ? first === i : overlaps(cue, p.start, p.text)))}
              isTapped={tapped === i}
              hasBookmark={bookmarkedStarts.has(p.start)}
              isActive={activeParagraph === p.start}
              matching={canPlayParagraph}
              isRoving={roving === i}
              bookmarkBusy={bookmarkBusy}
              onParagraphPointerDown={handleParagraphPointerDown}
              onParagraphClick={handleParagraphClick}
              onParagraphKeyDown={handleParagraphKeyDown}
              onBookmarkClick={handleBookmarkClick}
            />
            {tapped === i && (
              <div className="rl-actrow" ref={row}>
                <button
                  type="button"
                  className="rl-pill"
                  onClick={() => seek(i)}
                >
                  <Icon name="play" />
                  {wordMode || wordParagraphFallback ? '从这段播放' : '从所在块开头播放'}
                </button>
              </div>
            )}
          </Fragment>
        ))}
      </div>
    </>
  );
}
