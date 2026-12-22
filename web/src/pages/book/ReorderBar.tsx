import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import './ReorderBar.css';
import {useEffect,useLayoutEffect,useRef} from 'react';
export function ReorderBar({busy,picked,canUndo,onUndo,onDone}:{busy:boolean;picked:boolean;canUndo:boolean;onUndo:()=>void;onDone:()=>void}){
 const done=useRef<HTMLButtonElement>(null);useEffect(()=>{done.current?.focus({preventScroll:true});},[]);
 useLayoutEffect(()=>{const bar=done.current?.closest<HTMLElement>('.book-reorder-bar'),page=bar?.closest<HTMLElement>('.book-page');if(!bar||!page)return;const measure=()=>page.style.setProperty('--reorder-bar-height',`${bar.getBoundingClientRect().height}px`),observer=new ResizeObserver(measure);observer.observe(bar);measure();return()=>{observer.disconnect();page.style.removeProperty('--reorder-bar-height');};},[]);
 return <div className="book-reorder-bar" role="region" aria-label="调整顺序"><Icon name="sort"/><span className="grow"><b>正在调整顺序</b><small>拖动 ⋮⋮ 移动章或节，也可以聚焦手柄后用方向键。每次放下都会立即保存。</small></span><Button disabled={busy||picked||!canUndo} title={busy?'正在保存顺序':picked?'请先放下或取消拿起的项':!canUndo?'还没有可以撤销的调整':undefined} onClick={onUndo}>撤销上一步</Button><Button ref={done} variant="primary" disabled={busy} title={busy?'正在保存顺序':undefined} onClick={onDone}>完成</Button></div>;
}
