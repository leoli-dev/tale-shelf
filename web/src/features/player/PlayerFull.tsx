import {AudioDownload} from '../../ui/AudioDownload';
import { useRef, type MouseEvent as ReactMouseEvent } from 'react';
import { Sheet } from '../../ui/Sheet';
import { BookCover } from '../../ui/BookCover';
import { Icon } from '../../ui/Icon';
import { Button } from '../../ui/Button';
import { Tag } from '../../ui/Tag';
import { sectionUrl } from '../library/data';
import { navigateToPlayerSection } from '../reading/read-along-locate';
import { usePlayer, usePlayerState } from './PlayerProvider';
import {
  PlayerOptions,
  PlayerTimeline,
  PlayerTransport,
  PlayerWaiting,
  PlayerFeedback,
  type RateProps,
} from './PlayerDock';
import './PlayerFull.css';
export function PlayerFull({
  close,
  generate,
  ...props
}: RateProps & { close: () => void; generate: () => void }) {
  const p = usePlayer(),
    s = usePlayerState(),
    track = s.queue[s.index],
    closingForNavigate = useRef(false);
  const sectionHref =
    s.book && track ? sectionUrl(s.book.id, track.chapterId, track.id) : null;
  const openSection = (event: ReactMouseEvent<HTMLAnchorElement>) => {
    if (
      event.defaultPrevented ||
      event.button !== 0 ||
      event.metaKey ||
      event.ctrlKey ||
      event.shiftKey ||
      event.altKey
    )
      return;
    event.preventDefault();
    const live = p.snapshot(),
      liveTrack = live.queue[live.index];
    if (!live.book || !liveTrack) return;
    closingForNavigate.current = true;
    const result = navigateToPlayerSection(
      {
        bookId: live.book.id,
        chapterId: liveTrack.chapterId,
        sectionId: liveTrack.id,
        renditionId: live.rendition?.id ?? null,
      },
      () => p.snapshot(),
    );
    close();
    if (result === 'same-noop') {
      requestAnimationFrame(() => {
        if (!document.querySelector('dialog[open]')) {
          document.getElementById('main')?.focus({ preventScroll: true });
        }
      });
    }
  };
  return (
    <Sheet
      open
      dismissible
      onClose={close}
      shouldRestoreFocus={() => !closingForNavigate.current}
      title="播放器"
      closable={false}
      headerStart={
        <span className="player-full-context">
          正在播放 · {s.book?.chapters.find((c) => c.id === track?.chapterId)?.title}
        </span>
      }
      headerEnd={
        <Button variant="icon" aria-label="收起播放器" onClick={close}>
          <Icon name="collapse" />
        </Button>
      }
      className="player-full"
    >
      <div className="player-full-body" data-playing={s.phase === 'playing'}>
        <BookCover title={s.book?.title ?? '听书架'} src={s.book?.cover_url ?? undefined} />
        <div className="player-full-title">
          <h2>
            {sectionHref ? (
              <a
                href={sectionHref}
                className="player-full-link"
                aria-label={`前往正文：${track!.title}`}
                title="前往正在播放的正文位置"
                onClick={openSection}
              >
                <span>{track!.title}</span>
                <Icon name="arrow" />
              </a>
            ) : (
              track?.title ?? '正在读取…'
            )}
          </h2>
          <p>
            {s.rendition
              ? `${s.rendition.voice_display_name} · ${s.rendition.model_display_name}`
              : s.book?.title}
          </p>
        </div>
        <PlayerWaiting generate={generate} />
        <PlayerTimeline full />
        <PlayerTransport full />
        <PlayerOptions full {...props} />
        <PlayerFeedback full {...props} />
        <div className="player-versions">
          <span>本节播放版本</span>
          {!s.versions.length ? (
            <p>本节还没有音频</p>
          ) : (
            s.versions.map((r) => (
              <div className="player-version-row" key={r.id}>
                <Button
                  aria-label={`${r.voice_display_name} · ${r.model_display_name}`}
                  aria-pressed={r.id === s.rendition?.id}
                  disabled={s.phase === 'loading'}
                  title={s.phase === 'loading' ? '正在读取音频' : undefined}
                  onClick={() => void p.load(s.index, r.id)}
                >
                  {r.voice_display_name}
                </Button>
                <AudioDownload id={r.id} label={r.voice_display_name}/>
                {r.id === s.rendition?.id && <Tag>已选定</Tag>}
              </div>
            ))
          )}
        </div>
      </div>
    </Sheet>
  );
}
