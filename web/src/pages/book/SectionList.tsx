import {useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode} from 'react';
import type {Section} from '../../features/library/data';

const blockSize = 24;
type Observe = (node: HTMLLIElement, change: (nearby: boolean) => void) => () => void;

// Share one viewport observer across the book, including many short chapters.
// Each block owns its updates so scrolling doesn't re-render the whole directory.
export function useSectionWindow(total: number): Observe | null {
  const enabled = total > 4 * blockSize;
  return useMemo(() => {
    if (!enabled || typeof IntersectionObserver === 'undefined') return null;
    const listeners = new Map<Element, (nearby: boolean) => void>();
    const observer = new IntersectionObserver(entries => {
      for (const entry of entries) listeners.get(entry.target)?.(entry.isIntersecting);
    }, {rootMargin: '900px 0px'});
    return (node, change) => {
      listeners.set(node, change);
      observer.observe(node);
      return () => {
        observer.unobserve(node);
        listeners.delete(node);
      };
    };
  }, [enabled]);
}

type Rows = {
  sections: Section[];
  renderRow: (section: Section, index: number, compact: boolean) => ReactNode;
};

export function SectionList({sections, renderRow, observe, pinned, first}: Rows & {
  observe: Observe | null;
  pinned: string | null;
  first: boolean;
}) {
  // Home/End, cross-chapter moves and cancellation need a handle mounted
  // during the commit, before useReorder attempts to restore keyboard focus.
  const picked = pinned ? sections.findIndex(s => s.id === pinned) : -1;
  return (
    <ol className="p0-sections" style={{'--section-digits': String(sections.length).length} as CSSProperties}>
      {!observe ? sections.map((s, i) => renderRow(s, i, false))
      : Array.from({length: Math.ceil(sections.length / blockSize)}, (_, block) => {
        const start = block * blockSize;
        return <SectionBlock key={start} start={start} sections={sections} renderRow={renderRow}
          observe={observe} initial={first && start === 0} pinned={picked >= start && picked < start + blockSize} />;
      })}
    </ol>
  );
}

function SectionBlock({sections, renderRow, observe, start, initial, pinned}: Rows & {
  observe: Observe;
  start: number;
  initial: boolean;
  pinned: boolean;
}) {
  const node = useRef<HTMLLIElement>(null);
  const [nearby, setNearby] = useState(initial);
  const [focused, setFocused] = useState(false);
  useLayoutEffect(() => observe(node.current!, setNearby), [observe]);
  // Moving a focused handle between blocks can detach it without a blur event.
  useLayoutEffect(() => {
    if (focused && !node.current?.contains(document.activeElement)) setFocused(false);
  });
  const compact = !nearby && !focused && !pinned;
  const rows = sections.slice(start, start + blockSize);
  return (
    <li ref={node} role="presentation" className="section-block"
      style={{'--block-rows': rows.length} as CSSProperties}
      onFocus={() => setFocused(true)}
      onBlur={event => {
        if (!event.currentTarget.contains(event.relatedTarget)) setFocused(false);
      }}>
      <ol role="presentation" start={start + 1}>
        {rows.map((section, i) => renderRow(section, start + i, compact))}
      </ol>
    </li>
  );
}
