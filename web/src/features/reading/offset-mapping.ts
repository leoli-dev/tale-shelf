export function codepointOffset(text:string,utf16Offset:number){return Array.from(text.slice(0,Math.max(0,utf16Offset))).length;}
export function paragraphOffset(start:number,text:string,utf16Offset=0){return start+codepointOffset(text,utf16Offset);}
export function proportionalOffset(offset:number,oldLength:number,newLength:number){return oldLength===0?0:Math.min(newLength,Math.max(0,Math.floor(offset*newLength/oldLength)));}
export function selectionOffset(selection:Selection|null,root:HTMLElement):number|null{
 if(!selection||selection.isCollapsed||!selection.rangeCount)return null;
 const range=selection.getRangeAt(0),node=range.startContainer,paragraph=(node.nodeType===Node.ELEMENT_NODE?node as Element:node.parentElement)?.closest<HTMLElement>('p[data-start]');
 if(!paragraph||!root.contains(paragraph))return null;
 const before=range.cloneRange();before.selectNodeContents(paragraph.querySelector('.reading-paragraph-text')??paragraph);try{before.setEnd(node,range.startOffset);}catch{return null;}
 return Number(paragraph.dataset.start)+Array.from(before.toString()).length;
}
export function anchorParagraph(root:HTMLElement,offset:number){return Array.from(root.querySelectorAll<HTMLElement>('p[data-start]')).reverse().find(p=>Number(p.dataset.start)<=offset)??null;}
const flashes=new WeakMap<HTMLElement,ReturnType<typeof setTimeout>>();
export function clearBookmarkHighlight(p:HTMLElement){clearTimeout(flashes.get(p));p.classList.remove('reading-anchor','bookmark-flash');flashes.delete(p);}
export function jumpBookmark(root:HTMLElement,offset:number){
 const p=anchorParagraph(root,offset);if(!p)return;
 (root.closest?.('.section-main')??root).dispatchEvent?.(new CustomEvent('taleshelf:bookmark-jump',{detail:offset}));
 p.tabIndex=p.tabIndex<0?-1:p.tabIndex;
 p.focus({preventScroll:true});
 p.scrollIntoView({block:'start',behavior:matchMedia('(prefers-reduced-motion: reduce)').matches?'instant':'smooth'});
 clearTimeout(flashes.get(p));p.classList.add('reading-anchor','bookmark-flash');
 flashes.set(p,setTimeout(()=>clearBookmarkHighlight(p),1200));
 return p;
}
