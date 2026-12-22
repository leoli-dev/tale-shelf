import {navigate, navigationVisit} from '../navigation/navigation.ts';
import {sectionUrl} from '../library/data.ts';
import type {PlayerEngine} from '../player/player-engine.ts';

export type WarningLocateTarget = {
  bookId: string;
  chapterId: string;
  sectionId: string;
  renditionId: string;
  revisionId: string;
  isCurrentRevision: boolean;
  startChar: number;
  endChar: number;
  startMs: number;
  endMs: number;
};

export type WarningLocateRequest = {
  id: number;
  visitId: number;
  sectionId: string;
  revisionId: string;
  renditionId: string;
  startChar: number;
  endChar: number;
  startMs: number;
};

let serial = 0;
let pending: WarningLocateRequest | null = null;
let failure: string | null = null;
let playback: {id: number; controller: AbortController} | null = null;
const listeners = new Set<() => void>();
const failureListeners = new Set<() => void>();
function emit() { for (const listener of listeners) listener(); }
function emitFailure() { for (const listener of failureListeners) listener(); }

export function subscribeWarningLocate(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
export function subscribeWarningLocateFailure(listener: () => void) {
  failureListeners.add(listener);
  return () => { failureListeners.delete(listener); };
}
export function currentWarningLocate() { return pending; }
export function currentWarningLocateFailure() { return failure; }
export function clearWarningLocateFailure() {
  if (failure === null) return;
  failure = null;
  emitFailure();
}
function setFailure(message: string | null) {
  if (failure === message) return;
  failure = message;
  emitFailure();
}
function abortPlayback(id?: number) {
  if (!playback || (id !== undefined && playback.id !== id)) return;
  playback.controller.abort();
  playback = null;
}
export function clearWarningLocate(id?: number) {
  if (!pending || (id !== undefined && pending.id !== id)) return;
  pending = null;
  emit();
}
/** 取消已失效的定位请求及其启动的播放，避免过期版本接管播放器。 */
export function cancelWarningLocate(id?: number) {
  if (id !== undefined && (!pending || pending.id !== id)) return;
  pending = null;
  abortPlayback(id);
  emit();
}

export function warningSectionHref(target: Pick<WarningLocateTarget, 'bookId' | 'chapterId' | 'sectionId' | 'revisionId' | 'isCurrentRevision'>): string {
  const base = sectionUrl(target.bookId, target.chapterId, target.sectionId);
  return target.isCurrentRevision ? base : `${base}?revision=${encodeURIComponent(target.revisionId)}`;
}

function abortError() {
  const error = new Error('已取消警告定位。');
  error.name = 'AbortError';
  return error;
}

export async function playRenditionAt(player: Pick<PlayerEngine, 'snapshot' | 'subscribe' | 'start' | 'seek' | 'play'>, bookId: string, sectionId: string, renditionId: string, startMs: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) throw abortError();
  const snap = player.snapshot();
  const loaded = snap.queue[snap.index]?.id === sectionId && snap.rendition?.id === renditionId
    && ['ready', 'playing', 'paused', 'ended'].includes(snap.phase);
  if (!loaded) {
    // A newer warning request always wins, including while the same section is
    // still loading a different rendition. PlayerEngine.start() supersedes the
    // previous load through its serial fence.
    await player.start(bookId, sectionId, renditionId);
  }
  if (signal?.aborted) throw abortError();
  await new Promise<void>((resolve, reject) => {
    let settled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const onAbort = () => {
      if (settled) return;
      finish();
      reject(abortError());
    };
    const finish = () => {
      settled = true;
      unsubscribe();
      signal?.removeEventListener('abort', onAbort);
      if (timer !== undefined) clearTimeout(timer);
    };
    const check = () => {
      if (settled) return;
      if (signal?.aborted) { finish(); reject(abortError()); return; }
      const s = player.snapshot();
      if (s.error) { finish(); reject(new Error(s.error)); return; }
      const sameSection = s.queue[s.index]?.id === sectionId;
      if (sameSection && s.rendition?.id === renditionId
        && ['ready', 'playing', 'paused', 'ended'].includes(s.phase)) {
        finish();
        resolve();
        return;
      }
      if (s.phase !== 'loading' && s.phase !== 'idle'
        && (!sameSection || s.rendition?.id !== renditionId)) {
        finish();
        reject(abortError());
      }
    };
    const unsubscribe = player.subscribe(check);
    signal?.addEventListener('abort', onAbort);
    timer = setTimeout(() => {
      if (settled) return;
      finish();
      reject(new Error('音频载入超时，请重试。'));
    }, 15000);
    check();
  });
  if (signal?.aborted) throw abortError();
  player.seek(Math.max(0, startMs) / 1000);
  if (signal?.aborted) throw abortError();
  if (player.snapshot().phase !== 'playing') await player.play();
}

/**
 * 从警告指定的毫秒位置播放对应音频，定位到生成时冻结的正文。当前版本沿用普通阅读流程，
 * 旧音频打开对应的历史版本，不能将旧偏移套到新正文。
 */
export function locateFactoryWarning(target: WarningLocateTarget, player: Pick<PlayerEngine, 'snapshot' | 'subscribe' | 'start' | 'seek' | 'play'> | null) {
  if (typeof location === 'undefined') return null;
  const href = warningSectionHref(target);
  const current = location.pathname + location.search;
  const commit = (visitId: number) => {
    abortPlayback();
    setFailure(null);
    const id = ++serial;
    pending = {
      id,
      visitId,
      sectionId: target.sectionId,
      revisionId: target.revisionId,
      renditionId: target.renditionId,
      startChar: target.startChar,
      endChar: target.endChar,
      startMs: target.startMs,
    };
    emit();
    if (player) {
      const controller = new AbortController();
      playback = {id, controller};
      void playRenditionAt(player, target.bookId, target.sectionId, target.renditionId, target.startMs, controller.signal)
        .then(() => { if (playback?.id === id) playback = null; })
        .catch(error => {
          if (controller.signal.aborted || error?.name === 'AbortError') return;
          if (playback?.id === id) playback = null;
          setFailure(error instanceof Error && error.message ? error.message : '警告音频没有加载出来，请重试。');
        });
    }
  };
  if (current === href) {
    commit(navigationVisit().id);
  } else {
    navigate(href, {readAlongJump: true, onCommit: commit});
  }
  return href;
}
