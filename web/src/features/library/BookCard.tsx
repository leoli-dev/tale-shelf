import type { CSSProperties } from 'react';
import { BookCover } from '../../ui/BookCover';
import { Icon } from '../../ui/Icon';
import type { Summary } from './data';
export function BookCard({ item, list = false }: { item: Summary; list?: boolean }) {
  return (
    <li>
      <a href={`/books/${item.id}`}>
        <span className="library-cover">
          <BookCover variant="shelf" title={item.title} src={item.cover_url ?? undefined} />
          {item.has_listening && (
            <span className="library-listen" role="img" aria-label="有收听进度">
              <Icon name="headphones" />
            </span>
          )}
          {item.read_ratio != null && (
            <span
              className="library-read"
              role="img"
              aria-label={`阅读进度 ${Math.round(item.read_ratio * 100)}%`}
            >
              <span
                style={
                  { '--progress': `${Math.min(100, Math.max(0, item.read_ratio * 100))}%` } as CSSProperties
                }
              />
            </span>
          )}
        </span>
        <b>{item.title}</b>
        <small>{item.author || '未填写作者'}</small>
        {list && (
          <span className="book-stats">
            {item.chapter_count} 章 · {item.section_count} 节 · {item.char_count.toLocaleString('zh-CN')} 字
          </span>
        )}
      </a>
    </li>
  );
}
