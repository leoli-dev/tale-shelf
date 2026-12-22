import { useEffect, useRef } from "react";
import type { ReactNode } from "react";
import { Button } from "../../ui/Button";
import { Icon } from "../../ui/Icon";
import { ReorderHandle } from "../../ui/ReorderHandle";
import type { ReturnTypeOfReorder } from "../../features/reorder/types";
import type { Chapter } from "../../features/library/data";
import "./ChapterRow.css";
export function ChapterRow({
  chapter,
  expanded,
  onToggle,
  reorder,
  menu,
  busy,
  selection,
  reordering = false,
}: {
  chapter: Chapter;
  expanded: boolean;
  onToggle: () => void;
  reorder: ReturnTypeOfReorder;
  menu: ReactNode;
  busy: boolean;
  reordering?: boolean;
  selection?: { count: number; toggle: () => void };
}) {
  const checkbox = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (checkbox.current)
      checkbox.current.indeterminate =
        !!selection &&
        selection.count > 0 &&
        selection.count < chapter.sections.length;
  }, [selection?.count, chapter.sections.length]);
  const Row = selection ? "label" : "div";
  return (
    <Row
      className={`p0-chapter ${reorder.active === chapter.id ? "lifted" : ""}`}
      data-section-group={chapter.id}
    >
      {selection ? (
        <span className="bt-pick">
          <input
            ref={checkbox}
            type="checkbox"
            aria-label={"选择 " + chapter.title + " 的全部节"}
            checked={
              !!chapter.sections.length &&
              selection.count === chapter.sections.length
            }
            disabled={!chapter.sections.length}
            title={!chapter.sections.length ? "这一章还没有节" : undefined}
            onChange={selection.toggle}
          />
        </span>
      ) : reordering ? (
        <ReorderHandle
          id={chapter.id}
          title={chapter.title}
          reorder={reorder}
          disabled={busy}
        />
      ) : null}
      <Button
        variant="icon"
        aria-label={`${expanded ? "折叠" : "展开"} ${chapter.title}`}
        aria-expanded={expanded}
        onClick={onToggle}
      >
        <Icon name="chevron" />
      </Button>
      <h2 id={`chapter-heading-${chapter.id}`} tabIndex={-1}>{chapter.title}</h2>
      <span className="count">
        {selection
          ? `已选 ${selection.count} / ${chapter.sections.length} 节`
          : `${chapter.sections.length} 节`}
      </span>
      {!selection && !reordering && menu}
    </Row>
  );
}
