import {useEffect} from 'react';
import type {PlayerEngine} from './player-engine.ts';

// Retry an initially blocked page once ownership returns to idle, without
// retrying this page's own missing/failed preparation or reacting to each poll.
export function usePreparedSection(player:PlayerEngine,bookId:string,sectionId:string,renditionId:string|null|undefined,revision?:string){
 useEffect(()=>{
  if(!renditionId)return;
  const owner={};
  let active=true,scheduled=false,waiting=player.snapshot().phase!=='idle';
  const unsubscribe=player.subscribe(()=>{
   if(!waiting||scheduled||player.snapshot().phase!=='idle')return;
   scheduled=true;
   queueMicrotask(()=>{scheduled=false;if(active&&player.snapshot().phase==='idle'){waiting=false;void player.prepare(bookId,sectionId,owner,revision);}});
  });
  void player.prepare(bookId,sectionId,owner,revision);
  return()=>{active=false;unsubscribe();player.releasePreparation(owner);};
 },[player,bookId,sectionId,renditionId,revision]);
}
