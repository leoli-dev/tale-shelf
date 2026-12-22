import type { ReturnTypeOfReorder } from '../features/reorder/types';
import { Icon } from './Icon';
import './ReorderHandle.css';
export function ReorderHandle({id,title,reorder,disabled}:{id:string;title:string;reorder:ReturnTypeOfReorder;disabled:boolean}) {return <button ref={node=>reorder.register(id,node)} className="p0-handle" data-reorder-handle data-reorder-id={id} aria-label={`移动 ${title}`} aria-pressed={reorder.active===id} aria-describedby="reorder-help" disabled={disabled} title={disabled?(reorder.disabledReason??'操作暂不可用，请稍后再试。'):undefined} onBlur={()=>reorder.blur(id)} onKeyDown={e=>reorder.key(id,e)} onPointerDown={e=>reorder.pointer(id,e)}><Icon name="grip"/></button>;}
