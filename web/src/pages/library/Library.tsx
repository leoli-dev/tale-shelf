import { useSiteStyle } from '../../theme/siteAppearance';
import { recoverLibraryFocus } from './libraryFocus';
import { BookCover } from '../../ui/BookCover';
import { Signal } from '../../ui/Signal';
import { useDismissDetails } from '../../ui/useDismissDetails';
import { ResumeCard } from '../../features/library/ResumeCard';
import { Segmented } from '../../ui/Segmented';
import { BookCard } from '../../features/library/BookCard';
import { libraryPage, mergeBooks } from '../../features/library/library-page';
import '../../ui/Form.css';
import { useEffect, useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { createPortal } from 'react-dom';
import { ImportStatus } from '../../features/import/ImportStatus';
import { Icon } from '../../ui/Icon';
import { Button } from '../../ui/Button';
import { Sheet } from '../../ui/Sheet';
import { Banner } from '../../ui/Banner';
import { json, message, navigate, type Summary, type Api } from '../../features/library/data';
import './Library.css';
export function Library({ api, headerActions }: { api: Api; headerActions?: HTMLElement | null }) {
  const [items, setItems] = useState<Summary[]>([]),
    [cursor, setCursor] = useState<string | null>(null),
    [query, setQuery] = useState(''),
    [search, setSearch] = useState(''),
    [busy, setBusy] = useState(false),
    [loading, setLoading] = useState(true),
    [loaded, setLoaded] = useState(false),
    [error, setError] = useState(''),
    [open, setOpen] = useState(false),
    [mobileSearch, setMobileSearch] = useState(new URLSearchParams(location.search).get('search') === '1');
  const [sort, setSort] = useState<'activity' | 'title'>(() => {
    try {
      return localStorage.getItem('taleshelf.library.sort') === 'title' ? 'title' : 'activity';
    } catch {
      return 'activity';
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem('taleshelf.library.sort', sort);
    } catch {
      /* Storage can be unavailable. */
    }
  }, [sort]);
  const [total, setTotal] = useState(0),
    [applied, setApplied] = useState<{ search: string; sort: string } | null>(null);
  const replacing = loaded && applied?.search !== search;
  const serial = useRef(0),
    searchInput = useRef<HTMLInputElement>(null),
    searchTrigger = useRef<HTMLButtonElement>(null),
    add = useRef<HTMLDetailsElement>(null);
  useEffect(() => {
    const timer = setTimeout(() => setSearch(query), 300);
    return () => clearTimeout(timer);
  }, [query]);
  useLayoutEffect(() => {
    if (headerActions && new URLSearchParams(location.search).get('search') === '1')
      searchInput.current?.focus();
  }, [headerActions]);
  async function load(more = false) {
    const token = ++serial.current;
    if (!more) setCursor(null);
    setLoading(true);
    setError('');
    try {
      const page = libraryPage(
        await api.request('/books', {
          query: { q: search, sort, limit: '30', ...(more && cursor ? { cursor } : {}) },
        }),
      );
      if (token !== serial.current) return;
      setItems((previous) => (more ? mergeBooks(previous, page.items) : mergeBooks([], page.items)));
      setCursor(page.next_cursor);
      setTotal(page.total);
      setApplied({ search, sort });
      setLoaded(true);
    } catch (e) {
      if (token === serial.current) setError(message(e));
    } finally {
      if (token === serial.current) setLoading(false);
    }
  }
  useEffect(() => {
    void load();
    return () => {
      serial.current++;
    };
  }, [api, search, sort]);
  async function create(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    setBusy(true);
    setError('');
    const form = new FormData(e.currentTarget);
    try {
      const result = (await api.request('/books', {
        method: 'POST',
        ...json({ title: form.get('title'), author: form.get('author') }),
      })) as { id: string };
      navigate(`/books/${result.id}`);
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  }
  useDismissDetails(add);
  const orbit = useSiteStyle() === 'orbit-glass';
  const [view, setView] = useState<'shelf' | 'list'>(() => {
    try {
      return localStorage.getItem('taleshelf.library.view') === 'list' ? 'list' : 'shelf';
    } catch {
      return 'shelf';
    }
  });
  useEffect(() => {
    try {
      localStorage.setItem('taleshelf.library.view', view);
    } catch {
      /* Private mode */
    }
  }, [view]);
  const page = useRef<HTMLDivElement>(null);
  const toolbarRoot = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const layout = () => recoverLibraryFocus(page.current, toolbarRoot.current);
    // The parent applies the site style after child layout effects.
    queueMicrotask(layout);
    const phone = window.matchMedia('(max-width:767px)');
    phone.addEventListener('change', layout);
    return () => phone.removeEventListener('change', layout);
  }, [orbit, view]);
  const toolbar = (
    <div ref={toolbarRoot} className={`library-toolbar ${mobileSearch ? 'searching' : ''}`}>
      <Button
        ref={searchTrigger}
        variant="icon"
        className="library-search-trigger"
        aria-label="搜索书库"
        onClick={() => {
          setMobileSearch(true);
          requestAnimationFrame(() => searchInput.current?.focus());
        }}
      >
        <Icon name="search" />
      </Button>
      <div className="library-search">
        <label htmlFor="library-search">
          <span className="sr">搜索书名或作者</span>
          <Icon name="search" />
          <input
            id="library-search"
            ref={searchInput}
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索书名或作者"
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                setQuery('');
                setMobileSearch(false);
                requestAnimationFrame(() => searchTrigger.current?.focus());
              }
            }}
          />
        </label>
        <Button
          className="search-close library-search-close"
          variant="icon"
          aria-label="取消搜索"
          onClick={() => {
            setQuery('');
            setMobileSearch(false);
            requestAnimationFrame(() => searchTrigger.current?.focus());
          }}
        >
          取消
        </Button>
      </div>
      <details
        ref={add}
        className="library-add"
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            add.current?.removeAttribute('open');
            add.current?.querySelector('summary')?.focus();
          }
        }}
      >
        <summary className={orbit ? "ts-button ts-primary" : undefined} aria-label="添加书籍">
          <Icon name="plus" />
          <span>添加书籍</span>
          <Icon name="chevron" />
        </summary>
        <nav>
          <Button
            onClick={() => {
              add.current?.removeAttribute('open');
              setOpen(true);
            }}
          >
            <Icon name="book" />
            新建书
          </Button>
          <a href="/import/new">
            <Icon name="folder" />
            导入文件夹
          </a>
        </nav>
      </details>
    </div>
  );
  return (
    <div ref={page} className="library-page">
      {headerActions ? createPortal(toolbar, headerActions) : toolbar}
      <ImportStatus api={api} library />
      <div className="resume-slot" data-search={!!query.trim()}>
        <ResumeCard api={api} fallback={orbit && !query.trim() && !applied?.search && sort === 'activity' && items[0] && <Spotlight item={items[0]} />} />
      </div>
      {error && (
        <Banner kind="warn">
          {error}
          <Button onClick={() => void load()}>重新加载</Button>
        </Banner>
      )}
      {loading && !loaded ? (
        <p role="status" className="route-loading">正在加载…</p>
      ) : !loaded ? null : !items.length && !replacing ? (
        <section className="library-empty">
          {orbit && (query.trim() ? <Signal icon="search" /> : <div className="empty-landscape" aria-hidden="true" />)}<div className="empty-copy">
            <h1 tabIndex={-1}>{search ? '没有找到符合条件的书籍' : '书架上还没有书'}</h1>
            <div className="library-card">
              <p>
                {search ? `书名或作者中没有「${search}」。` : '从一本新书开始，或导入已有的 TXT 文件夹。'}
              </p>
              <div className="library-tools">
                {search ? (
                  <Button variant="primary" onClick={() => setQuery('')}>
                    清除搜索
                  </Button>
                ) : (
                  <>
                    <Button variant="primary" onClick={() => setOpen(true)}>
                      <Icon name="plus" />
                      新建书
                    </Button>
                    <a className="ts-button" href="/import/new">
                      <Icon name="folder" />
                      导入文件夹
                    </a>
                  </>
                )}
              </div>
            </div>
          </div>
        </section>
      ) : (
        <>
          <section className="library-shelf">
            <div className="library-list-heading">
              <h2 tabIndex={-1}>{replacing ? '搜索结果' : applied?.search ? '搜索结果' : '全部书籍'}</h2>
              {!replacing && <span>{total} 本</span>}
              <label className="mobile-sort">
                <span>{sort === 'activity' ? '最近活动' : '按书名'}</span>
                <Icon name="chevron" />
                <select
                  value={sort}
                  aria-label="排序"
                  onChange={(e) => setSort(e.target.value === 'title' ? 'title' : 'activity')}
                >
                  <option value="activity">最近活动</option>
                  <option value="title">按书名</option>
                </select>
              </label>
              <Segmented
                label="排序"
                value={sort}
                options={[
                  { value: 'activity', label: '最近' },
                  { value: 'title', label: '书名' },
                ]}
                onChange={setSort}
              />
              <div className="view-switch" role="group" aria-label="书库视图">
                <Button
                  variant="icon"
                  aria-label="封面视图"
                  aria-pressed={view === 'shelf'}
                  onClick={() => setView('shelf')}
                >
                  <Icon name="grid" />
                </Button>
                <Button
                  variant="icon"
                  aria-label="列表视图"
                  aria-pressed={view === 'list'}
                  onClick={() => setView('list')}
                >
                  <Icon name="rows" />
                </Button>
              </div>
            </div>
            {replacing ? (
              <p role="status">{loading ? '正在搜索…' : '搜索未完成，请重新加载。'}</p>
            ) : (
              <ul
                className="library-grid"
                data-view={view}
                aria-label={applied?.search ? '搜索结果' : '全部书籍'}
                aria-busy={loading}
              >
                {items.map((item) => (
                  <BookCard key={item.id} item={item} list={view === 'list'} />
                ))}
              </ul>
            )}
            {cursor && !replacing && (
              <Button
                disabled={loading}
                title={loading ? '正在加载书籍' : undefined}
                onClick={() => void load(true)}
              >
                {loading ? '正在加载…' : '加载更多'}
              </Button>
            )}
          </section>
        </>
      )}
      <Sheet open={open} onClose={() => setOpen(false)} closeDisabled={busy} title="新建书籍">
        <form className="library-form" onSubmit={create}>
          <label>
            新书书名
            <input data-initial-focus name="title" maxLength={200} required disabled={busy} />
          </label>
          <label>
            作者（可选）
            <input name="author" maxLength={200} disabled={busy} />
          </label>
          {error && <p role="alert">{error}</p>}
          <div className="library-tools">
            <Button variant="primary" type="submit" disabled={busy}>
              {busy ? '正在创建…' : '创建书籍'}
            </Button>
            <Button disabled={busy} onClick={() => setOpen(false)}>
              关闭
            </Button>
          </div>
        </form>
      </Sheet>
    </div>
  );
}

function Spotlight({ item }: { item: Summary }) {
  const action = useRef<HTMLAnchorElement>(null);
  useLayoutEffect(() => {
    const link = action.current;
    return () => {
      // Reading Room has no spotlight. Keep the same book reachable in the grid.
      if (!link || document.activeElement !== link) return;
      const grid = link.closest('.library-page')?.querySelector('.library-grid');
      grid?.querySelector<HTMLAnchorElement>(`a[href="/books/${item.id}"]`)?.focus();
    };
  }, [item.id]);
  return (
    <section className="resume-card library-spotlight" aria-label="最近动态">
      <BookCover title={item.title} src={item.cover_url ?? undefined} variant="shelf" />
      <div className="resume-card-info">
        <span className="resume-card-kicker">
          <Icon name="history" />
          最近动态
        </span>
        <h2>{item.title}</h2>
        <span className="resume-card-where">
          {item.author && item.author + ' · '}
          {item.chapter_count} 章 · {item.section_count} 节
        </span>
      </div>
      <div className="resume-card-action">
        <a ref={action} className="ts-button ts-primary" href={'/books/' + item.id}>
          打开书籍
          <Icon name="arrow" />
        </a>
      </div>
    </section>
  );
}
