import { useSiteStyle } from '../theme/siteAppearance';
import './cover.css';

type Props = { title: string; src?: string; compact?: boolean; variant?: 'shelf' };

// Keep a book's binding consistent from the library to the mini player.
function binding(title: string) {
  let hash = 0;
  for (const char of title) hash = (Math.imul(hash, 31) + char.codePointAt(0)!) | 0;
  return Math.imul(hash, 0x9e3779b1) >>> 29;
}

export function BookCover({ title, src, compact = false, variant }: Props) {
  const orbit = useSiteStyle() === 'orbit-glass';
  const tone = orbit
    ? (Array.from(title).reduce((n, c) => Math.imul(n ^ c.codePointAt(0)!, 16777619), 2166136261) >>> 16) % 8
    : binding(title);
  return (
    <div
      className={`book-cover ${compact ? 'compact' : ''} ${variant === 'shelf' ? 'book-cover-shelf' : ''} cover-tone-${tone}`}
      aria-hidden="true"
    >
      {src ? (
        <img className="cover-custom" src={src} alt="" />
      ) : (
        <>
          {!orbit && tone >= 4 && (
            <img className="cover-print" src={`/brand/print-${tone}.svg`} alt="" />
          )}
          <span className="cover-title" data-long={Array.from(title).length > 5}>
            {compact ? Array.from(title)[0] : title}
          </span>
        </>
      )}
    </div>
  );
}
