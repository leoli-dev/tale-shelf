import {useLayoutEffect,useRef} from 'react';

// Retain the drawn auto-column layout when it fits. A catalog name can be up
// to 200 characters, so switch to wrapping columns when its intrinsic width
// would push a control beyond the card. Measure the card, not the clipped shell.
export function useBoundedModelTable(contents:unknown){
 const table=useRef<HTMLTableElement>(null);
 useLayoutEffect(()=>{
  const node=table.current,card=node?.closest<HTMLElement>('.p0-card');
  if(!node||!card)return;
  let lastWidth=-1;
  function measure(){
   if(!node||!card)return;
   node.classList.remove('provider-models-bounded');
   const style=getComputedStyle(card),bounds=card.getBoundingClientRect();
   const right=bounds.right-parseFloat(style.borderRightWidth)-parseFloat(style.paddingRight);
   node.classList.toggle('provider-models-bounded',node.getBoundingClientRect().right>right+0.5);
  }
  measure();
  const observer=new ResizeObserver(entries=>{
   const width=entries[0].contentRect.width;
   if(width===lastWidth)return;
   lastWidth=width;measure();
  });
  observer.observe(card);return()=>observer.disconnect();
 },[contents]);
 return table;
}
