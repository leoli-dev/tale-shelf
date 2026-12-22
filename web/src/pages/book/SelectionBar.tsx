import type {MouseEventHandler} from "react";
import { Button } from "../../ui/Button";
import type { Section } from "../../features/library/data";
import "./SelectionBar.css";
export function SelectionBar({
  sections,
  onCancel,
  onGenerate,
}: {
  sections: Section[];
  onCancel: () => void;
  onGenerate: MouseEventHandler<HTMLButtonElement>;
}) {
  const audio = sections.filter((s) => s.audio.has_current).length;
  return (
    <div className="bt-selbar">
      <div className="grow" role="status">
        {sections.length ? (
          <>
            已选 {sections.length} 节{"　"}
            {sections.reduce((n, s) => n + s.char_count, 0).toLocaleString()} 字
            {audio > 0 && (
              <small>其中 {audio} 节已有当前版本音频，默认会跳过。</small>
            )}
          </>
        ) : (
          <>
            还没有勾选节<small>点节或章前面的方框来勾选。Esc 退出选择。</small>
          </>
        )}
      </div>
      <Button onClick={onCancel}>取消选择</Button>
      <Button
        variant="primary"
        disabled={!sections.length}
        title={!sections.length ? "先勾选要生成的节" : undefined}
        onClick={onGenerate}
      >
        生成选中的节
      </Button>
    </div>
  );
}
