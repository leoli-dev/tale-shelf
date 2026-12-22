import {useState} from 'react';
import {Banner} from '../../ui/Banner';
import {ConfirmDialog} from '../../ui/ConfirmDialog';
import type {Replacement} from './replacements';
import './ReplacementReview.css';

function summary(items: readonly Replacement[]) {
  const count = items.reduce((n, item) => n + item.count, 0);
  return `${items.length} 节正文中有 ${count.toLocaleString()} 处符号需要替换`;
}

function AffectedSections({items}: {items: readonly Replacement[]}) {
  return (
    <ul className="replacement-items" aria-label="需要替换符号的节">
      {items.map(({label, count}, i) => (
        <li key={i}><span>{label}</span><span>{count.toLocaleString()} 处</span></li>
      ))}
    </ul>
  );
}

export function ReplacementNotice({items}: {items: readonly Replacement[]}) {
  const [expanded, setExpanded] = useState(false);
  if (!items.length) return null;
  return (
    <Banner icon="edit">
      <strong>{summary(items)}</strong>
      <div>Speech Factory 无法朗读这些符号。确认后才会保存替换后的正文。</div>
      {items.length <= 3 ? <AffectedSections items={items}/> : (
        <details className="replacement-details" onToggle={event => setExpanded(event.currentTarget.open)}>
          <summary>查看涉及的 {items.length} 节</summary>
          {expanded && <AffectedSections items={items}/>}
        </details>
      )}
    </Banner>
  );
}

export function ReplacementDialog({items, skipped = 0, onClose, onConfirm}: {
  items: readonly Replacement[];
  skipped?: number;
  onClose: () => void;
  onConfirm: () => void;
}) {
  return (
    <ConfirmDialog open danger={false} className="replacement-dialog"
      title="自动替换符号并导入？" label="确认替换并导入" cancelLabel="返回检查"
      onClose={onClose} onConfirm={onConfirm}>
      <p>{summary(items)}。只修改导入的正文，标题和本地文件保持原样。</p>
      <AffectedSections items={items}/>
      <ul className="replacement-rules">
        <li>半角方括号换成中文括号，如 <code>[图片]</code> 变为 <code>【图片】</code>。</li>
        <li><code>{'<|'}</code> 和 <code>{'|>'}</code> 中的竖线换成全角 <code>｜</code>。</li>
        <li>不支持的控制字符换成空格。保留换行和制表符。</li>
      </ul>
      {skipped > 0 && <p>本次还会跳过 {skipped} 个未就绪的文件。</p>}
    </ConfirmDialog>
  );
}
