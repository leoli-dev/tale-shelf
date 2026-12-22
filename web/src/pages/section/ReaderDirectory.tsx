import { memo, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { AudioStateIcon } from '../../features/library/AudioStateIcon';
import { sectionUrl, type Book, type Section } from '../../features/library/data';
import type { SectionAudio } from '../../features/tts/audio-data';
import { factoryJobSynthesizing, isFactoryJob } from '../../features/tts/factory';
import { BookCover } from '../../ui/BookCover';
import { Icon } from '../../ui/Icon';

type AudioState = Section['audio']['state'];

export function currentAudioState(audio: SectionAudio | null): AudioState | undefined {
  if (!audio) return;
  const jobs = audio.active_jobs;
  if (jobs.some(job => job.status === 'running' || (isFactoryJob(job) && factoryJobSynthesizing(job)))) return 'running';
  if (jobs.some(job => job.status !== 'failed')) return 'queued';
  if (jobs.length) return 'failed';
  if (audio.items.some(item => item.is_current_revision)) return 'current';
  return audio.items.length ? 'outdated_only' : 'none';
}

// A fresh snapshot has new DTO objects even when all but two rows are unchanged.
const SectionLink = memo(function SectionLink({href, title, current, state}: {
  href: string; title: string; current: boolean; state: AudioState;
}) {
  return (
    <li>
      <a href={href} aria-current={current ? 'page' : undefined}>
        <span>{title}</span>
        <AudioStateIcon audio={{state}} />
      </a>
    </li>
  );
});

export const ReaderDirectory = memo(function ReaderDirectory({book, chapterId, sectionId, audio, mobile}: {
  book: Book;
  chapterId: string;
  sectionId: string;
  audio?: AudioState;
  mobile: boolean;
}) {
  const [expanded, setExpanded] = useState(() => new Set([chapterId]));
  const list = useRef<HTMLOListElement>(null);

  useLayoutEffect(() => {
    setExpanded(previous => previous.has(chapterId) ? previous : new Set(previous).add(chapterId));
  }, [chapterId, sectionId]);

  // On phones the dialog must have opened before measuring its scroller.
  // Expanding unrelated chapters should leave the user's scroll position alone.
  const currentExpanded = expanded.has(chapterId);
  useEffect(() => {
    if (!currentExpanded) return;
    const current = list.current?.querySelector<HTMLElement>('[aria-current="page"]');
    current?.scrollIntoView({block: mobile ? 'center' : 'nearest'});
  }, [sectionId, currentExpanded, mobile]);

  function toggle(id: string) {
    setExpanded(previous => {
      const next = new Set(previous);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  return (
    <>
      {!mobile && (
        <div className="section-bookhead">
          <BookCover title={book.title} src={book.cover_url ?? undefined} />
          <div>
            <h1>{book.title}</h1>
            <span>{book.author}</span>
            <span>{book.chapters.length} 章　{book.chapters.reduce((n, c) => n + c.sections.length, 0)} 节</span>
          </div>
        </div>
      )}
      <nav aria-label="目录">
        <ol className="section-toc" ref={list}>
          {book.chapters.map(chapter => (
            <li key={chapter.id}>
              <button aria-expanded={expanded.has(chapter.id)} onClick={() => toggle(chapter.id)}>
                <Icon name="chevron" />{chapter.title}
              </button>
              {expanded.has(chapter.id) && (
                <ol>
                  {chapter.sections.map(section => (
                    <SectionLink key={section.id} title={section.title}
                      href={sectionUrl(book.id, chapter.id, section.id)}
                      current={section.id === sectionId}
                      state={section.id === sectionId && audio ? audio : section.audio?.state ?? 'none'} />
                  ))}
                </ol>
              )}
            </li>
          ))}
        </ol>
      </nav>
    </>
  );
});
