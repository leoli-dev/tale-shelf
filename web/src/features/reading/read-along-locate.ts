import { navigate, navigationVisit } from '../navigation/navigation.ts';
import { sectionUrl } from '../library/data.ts';
import type { PlayerState } from '../player/player-store.ts';

export type ReadAlongLocateTarget = {
  bookId: string;
  chapterId: string;
  sectionId: string;
  renditionId: string | null;
};

export type ReadAlongLocateRequest = ReadAlongLocateTarget & {
  id: number;
  visitId: number;
  crossPage: boolean;
};

export type ActiveReaderState = {
  path: string;
  sectionId: string;
  selector: string;
  revisionId: string;
  isCurrent: boolean;
};

let serial = 0;
let pending: ReadAlongLocateRequest | null = null;
let activeReader: ActiveReaderState | null = null;
const listeners = new Set<() => void>();

export function registerActiveReaderState(state: ActiveReaderState) {
  activeReader = state;
  return () => {
    if (activeReader === state) activeReader = null;
  };
}

function emit() {
  for (const listener of listeners) listener();
}

export function subscribeReadAlongLocate(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function currentReadAlongLocate(): ReadAlongLocateRequest | null {
  return pending;
}

export function clearReadAlongLocate(id?: number) {
  if (!pending) return;
  if (id !== undefined && pending.id !== id) return;
  pending = null;
  emit();
}

export function preserveReadAlongLocate(
  previousVisitId: number,
  nextVisitId: number,
  sectionId: string,
) {
  if (!pending || pending.visitId !== previousVisitId || pending.sectionId !== sectionId) return;
  pending = { ...pending, visitId: nextVisitId };
  emit();
}

export function hasPendingReadAlongLocate(
  sectionId: string,
  visitId = navigationVisit().id,
) {
  return !!pending && pending.sectionId === sectionId && pending.visitId === visitId;
}

export function resetReadAlongLocate() {
  pending = null;
  activeReader = null;
  emit();
}

export type LocateNavigationResult = 'committed' | 'deferred' | 'same-noop';

export function navigateToPlayerSection(
  target: ReadAlongLocateTarget,
  getLiveState?: () => Pick<PlayerState, 'phase' | 'error' | 'queue' | 'index' | 'rendition'>,
  loc: Pick<Location, 'pathname' | 'search' | 'hash'> = location,
): LocateNavigationResult {
  const href = sectionUrl(target.bookId, target.chapterId, target.sectionId);
  const current = loc.pathname + loc.search + loc.hash;
  const currentParams = new URLSearchParams(loc.search);
  const currentRevision = currentParams.get('revision') ?? '';
  const live = getLiveState?.();
  const main =
    typeof document !== 'undefined'
      ? document.querySelector<HTMLElement>('.section-main')
      : null;
  const readerState: ActiveReaderState | null =
    activeReader ??
    (main?.dataset?.readerPath
      ? {
          path: main.dataset.readerPath,
          sectionId: target.sectionId,
          selector: main.dataset.readerSelector ?? '',
          revisionId: main.dataset.readerRevision ?? '',
          isCurrent: main.dataset.readerCurrent === 'true',
        }
      : null);
  const confirmedCurrent =
    loc.pathname === href &&
    !!readerState &&
    readerState.path === href &&
    readerState.sectionId === target.sectionId &&
    readerState.selector === currentRevision &&
    readerState.isCurrent &&
    (!currentRevision || readerState.revisionId === currentRevision) &&
    (!live?.rendition?.revision_id ||
      live.rendition.revision_id === readerState.revisionId);
  const targetHref = confirmedCurrent ? current : href;
  const same = current === targetHref;
  const crossPage = !confirmedCurrent && (loc.pathname !== href || currentParams.has('revision'));
  if (!target.renditionId) {
    if (same) return 'same-noop';
    let committed = false;
    navigate(targetHref, {
      onCommit: () => {
        committed = true;
        clearReadAlongLocate();
      },
    });
    return committed ? 'committed' : 'deferred';
  }
  let committed = false;
  navigate(targetHref, {
    readAlongJump: true,
    onCommit: (visitId) => {
      committed = true;
      if (getLiveState) {
        const liveNow = getLiveState();
        const liveTrack = liveNow.queue[liveNow.index];
        if (
          liveNow.error ||
          !['ready', 'playing', 'paused', 'ended'].includes(liveNow.phase) ||
          liveTrack?.id !== target.sectionId ||
          liveNow.rendition?.id !== target.renditionId
        ) {
          clearReadAlongLocate();
          if (crossPage && typeof document !== 'undefined' && typeof requestAnimationFrame === 'function') {
            requestAnimationFrame(() => {
              if (navigationVisit().id === visitId && !document.querySelector('dialog[open]')) {
                document.getElementById('main')?.focus({ preventScroll: true });
              }
            });
          }
          return;
        }
      }
      pending = {
        ...target,
        id: ++serial,
        visitId,
        crossPage,
      };
      emit();
    },
  });
  return committed ? 'committed' : 'deferred';
}
