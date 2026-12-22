import { AudioStateIcon } from "../../features/library/AudioStateIcon";
import type { ReactNode } from "react";
import { ReorderHandle } from "../../ui/ReorderHandle";
import type { ReturnTypeOfReorder } from "../../features/reorder/types";
import { sectionUrl, type Section } from "../../features/library/data";
import "./SectionRow.css";
export function SectionRow({
  section,
  index,
  bookId,
  chapterId,
  reorder,
  menu,
  busy,
  selection,
  reordering = false,
}: {
  section: Section;
  index: number;
  bookId: string;
  chapterId: string;
  reorder: ReturnTypeOfReorder;
  menu: ReactNode;
  busy: boolean;
  reordering?: boolean;
  selection?: { checked: boolean; toggle: () => void };
}) {
  if (selection)
    return (
      <li
        className={"p0-srow selecting" + (selection.checked ? " picked" : "")}
      >
        <label className="section-selection">
          <span className="bt-pick">
            <input
              type="checkbox"
              aria-label={"选择 " + section.title}
              checked={selection.checked}
              onChange={selection.toggle}
            />
          </span>
          <span className="idx">{index + 1}</span>
          <span className="section-selection-title">{section.title}</span>
          <span className="chars">
            {section.char_count.toLocaleString()} 字
          </span>
          <AudioStateIcon audio={section.audio} />
          <span className="selection-menu-gap" />
        </label>
      </li>
    );
  return (
    <li
      className={`p0-srow ${reorder.active === section.id ? "lifted" : reorder.preview?.some((g) => g.items.indexOf(section.id) + 1 === g.items.indexOf(reorder.active ?? "")) ? "drop-after" : ""}`}
      data-drop-group={chapterId}
      data-drop-id={section.id}
    >
      {reordering && <ReorderHandle
        id={section.id}
        title={section.title}
        reorder={reorder}
        disabled={busy}
      />}
      <span className="idx">{index + 1}</span>
      <a tabIndex={reordering?-1:undefined} aria-disabled={reordering||undefined} onClick={e=>{if(reordering)e.preventDefault();}} href={reordering?undefined:sectionUrl(bookId, chapterId, section.id)}>{section.title}</a>
      <span className="chars">{section.char_count.toLocaleString()} 字</span>
      <AudioStateIcon audio={section.audio} />
      {reordering?<span/>:menu}
    </li>
  );
}
