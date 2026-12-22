import {useEffect,useLayoutEffect,useRef,useState} from 'react';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {Sheet} from '../../ui/Sheet';
import {Banner} from '../../ui/Banner';
import {ReaderSettings,PreferenceStatus} from './ReaderSettings';
import {jumpBookmark,clearBookmarkHighlight,proportionalOffset} from './offset-mapping';
import {json,type Api,sectionUrl} from '../library/data';
import type {SectionBookmarkState} from "./useSectionBookmarks";
import type {Snapshot} from '../history/snapshot';
import './ReaderTools.css';
import {navigationVisit} from '../navigation/navigation';
import {hasPendingReadAlongLocate} from './read-along-locate';
import {getScrollTarget,getViewportRect,setScrollTop,useMobileScrollLayout} from './scroll';
export function useReadingPosition(api:Api,snapshot:Snapshot|null,paused:boolean,routeReady=true){
 const timestamp=useRef(0),anchored=useRef('');
 const search=location.search;
 const visit=navigationVisit();
 const mobileLayout=useMobileScrollLayout();
 useLayoutEffect(()=>{
  if(!snapshot||paused||!routeReady)return;const main=document.querySelector<HTMLElement>('.section-main');if(!main)return;
  const scrollTarget=getScrollTarget(main);if(!scrollTarget)return;
  const query=new URLSearchParams(search),raw=query.get('offset');let frame:number|undefined;let highlighted:HTMLElement|null=null;
  const anchorKey=visit.id+search+snapshot.body.revision_id;
  const cancel=()=>{if(frame!==undefined)cancelAnimationFrame(frame);if(highlighted)clearBookmarkHighlight(highlighted);highlighted=null;};
  window.addEventListener('taleshelf:navigation-commit',cancel);
  if(hasPendingReadAlongLocate(snapshot.section.id,visit.id)){anchored.current=anchorKey;}
  else if(visit.kind!=='pop'&&anchored.current!==anchorKey&&query.get('bookmark')==='1'&&snapshot.body.revision_id!==snapshot.section.current_revision.id){anchored.current=anchorKey;setScrollTop(main,0);main.focus({preventScroll:true});}
  else if(visit.kind!=='pop'&&anchored.current!==anchorKey&&raw!==null&&/^\d+$/.test(raw)){anchored.current=anchorKey;frame=requestAnimationFrame(()=>{if(navigationVisit().id!==visit.id)return;const p=jumpBookmark(main,Math.min(Number(raw),snapshot.body.char_count));highlighted=p??null;});}
  let debounce:ReturnType<typeof setTimeout>|undefined;
  const report=(keepalive=false)=>{const top=getViewportRect(main).top;const paragraphs=Array.from(main.querySelectorAll<HTMLElement>('p[data-start]'));const first=paragraphs.find(p=>p.getBoundingClientRect().bottom>top);if(!first)return;timestamp.current=Math.max(Date.now(),timestamp.current+1);void api.request('/books/{book_id}/reading-progress',{method:'PUT',pathParams:{book_id:snapshot.section.book_id},keepalive,...json({section_id:snapshot.section.id,revision_id:snapshot.body.revision_id,char_offset:Number(first.dataset.start),client_ts_ms:timestamp.current})}).catch(()=>{});};
  const scroll=()=>{if(main.dataset.reflow)return;clearTimeout(debounce);debounce=setTimeout(()=>report(),2000);};const hidden=()=>{if(document.visibilityState==='hidden')report(true);};const pagehide=()=>report(true);
  scrollTarget.addEventListener('scroll',scroll,{passive:true});document.addEventListener('visibilitychange',hidden);window.addEventListener('pagehide',pagehide);
  return()=>{report(true);clearTimeout(debounce);cancel();window.removeEventListener('taleshelf:navigation-commit',cancel);scrollTarget.removeEventListener('scroll',scroll);document.removeEventListener('visibilitychange',hidden);window.removeEventListener('pagehide',pagehide);};
 },[api,snapshot,paused,search,visit.id,routeReady,mobileLayout]);
}
export function ReaderTools({snapshot,bookmarks}:{snapshot:Snapshot|null;bookmarks:SectionBookmarkState}){
 const [settings,setSettings]=useState(false);
 useEffect(() => {
   if (!settings) return;
   const close = () => setSettings(false);
   window.addEventListener('taleshelf:navigation-commit', close);
   return () => window.removeEventListener('taleshelf:navigation-commit', close);
 }, [settings]);
 useEffect(()=>{if(!snapshot)return;const listener=(e:Event)=>{const detail=(e as CustomEvent<number|{offset:number;source:HTMLElement}>).detail;void bookmarks.create(typeof detail==="number"?detail:detail.offset,typeof detail==="number"?document.activeElement as HTMLElement|null:detail.source);};window.addEventListener("taleshelf:bookmark",listener);return()=>window.removeEventListener("taleshelf:bookmark",listener);},[snapshot,bookmarks.create]);
 return <><Button variant="icon" aria-label="添加书签" disabled={!snapshot||bookmarks.busy} aria-description={bookmarks.busy?"正在处理，请稍候":undefined} title={bookmarks.busy?"正在处理，请稍候":"添加书签：选中文字或当前位置"} onMouseDown={e=>e.preventDefault()} onClick={e=>void bookmarks.create(undefined,e.currentTarget)}><Icon name="bookmarkPlus"/><span className="tool-caption">标记</span></Button><Button aria-label="阅读设置" onClick={()=>setSettings(true)}><span>Aa</span><span className="tool-caption">排版</span></Button><Sheet dismissible className="reader-settings-sheet" open={settings} onClose={()=>setSettings(false)} title="阅读设置" headerEnd={<PreferenceStatus/>}><ReaderSettings reader/></Sheet></>;
}
export function BookmarkBanner({snapshot}:{snapshot:Snapshot}){const {body,section}=snapshot;const query=new URLSearchParams(location.search);if(query.get('bookmark')!=='1'||body.revision_id===section.current_revision.id)return null;const offset=Number(query.get('offset')??0),current=sectionUrl(section.book_id,section.chapter_id,section.id)+`?offset=${proportionalOffset(offset,body.char_count,section.current_revision.char_count)}`;return <Banner kind="warn" id="bookmark-revision">这个书签建在第 {body.number} 版正文上，现在是第 {section.current_revision.number} 版。<a href={current}>在当前版本中打开</a><a href={`${sectionUrl(section.book_id,section.chapter_id,section.id)}?revision=${body.revision_id}&offset=${offset}`}>查看第 {body.number} 版</a></Banner>;}
