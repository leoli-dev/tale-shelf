import { AudioStateIcon } from "../../features/library/AudioStateIcon";
import type { ReactNode } from "react";
import { ReorderHandle } from "../../ui/ReorderHandle";
import type { ReturnTypeOfReorder } from "../../features/reorder/types";
import { sectionUrl, type Section } from "../../features/library/data";
import "./SectionRow.css";
export function SectionRow({
  section,
  compact = false,
  index,
  total,
  dropAfter,
  bookId,
  chapterId,
  reorder,
  menu,
  busy,
  selection,
  reordering = false,
}: {
  section: Section;
  compact?: boolean;
  index: number;
  total: number;
  dropAfter: boolean;
  bookId: string;
  chapterId: string;
  reorder: ReturnTypeOfReorder;
  menu: ReactNode;
  busy: boolean;
  reordering?: boolean;
  selection?: { checked: boolean; toggle: () => void };
}) {
  // The presentational block wrappers must not erase list semantics on rows.
  const item = {role: "listitem", "aria-posinset": index + 1, "aria-setsize": total};
  const row = compact ? "p0-srow compact" : "p0-srow";
  const number = !compact && <span className="idx">{index + 1}</span>;
  const details = !compact && (
    <>
      <span className="chars">{section.char_count.toLocaleString()} 字</span>
      <AudioStateIcon audio={section.audio} />
    </>
  );
  if (selection)
    return (
      <li
        {...item}
        className={row + " selecting" + (selection.checked ? " picked" : "")}
      >
        <label className="section-selection">
          {!compact && <span className="bt-pick">
            <input
              type="checkbox"
              aria-label={"选择 " + section.title}
              checked={selection.checked}
              onChange={selection.toggle}
            />
          </span>}
          {number}
          <span className="section-selection-title">{section.title}</span>
          {details}
          {!compact && <span className="selection-menu-gap" />}
        </label>
      </li>
    );
  return (
    <li
      {...item}
      className={row + (reorder.active === section.id ? " lifted" : dropAfter ? " drop-after" : "")}
      data-drop-group={chapterId}
      data-drop-id={section.id}
    >
      {!compact && reordering && <ReorderHandle
        id={section.id}
        title={section.title}
        reorder={reorder}
        disabled={busy}
      />}
      {number}
      <a
        id={`book-section-${section.id}`}
        tabIndex={reordering ? -1 : undefined}
        aria-disabled={reordering || undefined}
        onClick={reordering ? event => event.preventDefault() : undefined}
        href={reordering ? undefined : sectionUrl(bookId, chapterId, section.id)}
      >
        {section.title}
      </a>
      {details}
      {!compact && (reordering ? <span/> : menu)}
    </li>
  );
}
