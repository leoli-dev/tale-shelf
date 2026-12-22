import {useEffect,useMemo,useRef,useState} from 'react';
import {Button} from '../../ui/Button';
import {ActionMenu} from '../../ui/ActionMenu';
import {Icon} from '../../ui/Icon';
import {Sheet} from '../../ui/Sheet';
import {focusIntent,reachable} from './focus-intent';
import {positionUrl,type Bookmark} from './data';
import {navigate} from '../library/data';
import {paragraphs} from '../history/paragraph-offsets';
import type {Snapshot} from '../history/snapshot';
import type {SectionBookmarkState} from './useSectionBookmarks';
import {getIntersectionRoot,getViewportRect,useMobileScrollLayout} from './scroll';
import './SectionBookmarks.css';

function bookmarkTime(ms:number){
 const date=new Date(ms),today=new Date(),yesterday=new Date();yesterday.setDate(today.getDate()-1);
 const clock=date.toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit',hour12:false});
 return date.toDateString()===today.toDateString()?`今天 ${clock}`:date.toDateString()===yesterday.toDateString()?`昨天 ${clock}`:date.toLocaleDateString('zh-CN',{month:'long',day:'numeric'});
}
export function bookmarkHref(b:Bookmark,snapshot:Snapshot){
 if(!b.is_current_revision||b.revision_id!==snapshot.body.revision_id)return positionUrl(b);
 const query=new URLSearchParams(location.search);query.set('offset',String(b.char_offset));query.delete('bookmark');
 return `${location.pathname}?${query}${location.hash}`;
}
export function BookmarkFeedback({bookmarks}:{bookmarks:SectionBookmarkState}){return bookmarks.error?<p className="section-bookmarks-feedback" role="alert">{bookmarks.error}<Button disabled={bookmarks.busy||bookmarks.loading} onClick={()=>void bookmarks.refresh()}>重新读取</Button></p>:null;}
export function SectionBookmarks({bookmarks,snapshot,mobile=false,onJump}:{bookmarks:SectionBookmarkState;snapshot:Snapshot;mobile?:boolean;onJump?:()=>void}){
 const [visible,setVisible]=useState<Set<number>>(new Set()),container=useRef<HTMLDivElement>(null);
 const ps=useMemo(()=>paragraphs(snapshot.body.text),[snapshot.body.text]),revision=snapshot.body.revision_id;
 const mobileLayout=useMobileScrollLayout();
 useEffect(()=>{
  const main=document.querySelector<HTMLElement>('.section-main');if(!main||typeof IntersectionObserver==='undefined')return;
  const root=getIntersectionRoot(main);
  const topInset=root?0:Math.max(0,Math.round(getViewportRect(main).top));
  const seen=new Set<number>();const observer=new IntersectionObserver(entries=>{for(const entry of entries){const offset=Number((entry.target as HTMLElement).dataset.start);if(entry.isIntersecting)seen.add(offset);else seen.delete(offset);}setVisible(new Set(seen));},{root,rootMargin:`-${topInset}px 0px -96px 0px`,threshold:0});
  main.querySelectorAll('p[data-start]').forEach(p=>observer.observe(p));return()=>observer.disconnect();
 },[snapshot,mobileLayout]);
 const add=<Button className="section-bookmarks-add" variant={mobile?'primary':undefined} disabled={bookmarks.busy} aria-description={bookmarks.busy?"正在处理，请稍候":undefined} title={bookmarks.busy?'正在处理，请稍候':undefined} onMouseDown={e=>e.preventDefault()} onClick={e=>void bookmarks.create(undefined,e.currentTarget)}><Icon name="plus"/>&nbsp;在当前位置加书签</Button>;
 return <div ref={container} data-bookmarks-pending={bookmarks.loading||(!bookmarks.loaded&&!bookmarks.error)} className={`section-bookmarks ${mobile?'mobile':''}`}>
  {!mobile&&add}
  <div className="section-bookmarks-list">
   {bookmarks.loading&&<p role="status">正在读取书签…</p>}
   {!bookmarks.editor&&<BookmarkFeedback bookmarks={bookmarks}/>}
   {bookmarks.loaded&&!bookmarks.items.length&&!bookmarks.error&&<p className="section-bookmarks-empty">这一节还没有书签。<br/>点段落左侧的书签标记，或用「在当前位置加书签」按钮添加。</p>}
   <ul aria-label="本节书签">{bookmarks.items.map(b=>{
    const index=ps.reduce((n,p,i)=>p.start<=b.char_offset?i:n,-1),active=b.revision_id===revision&&visible.has(ps[index]?.start);
    return <li key={b.id} className={active?'on':''} data-bookmark-id={b.id}>
     <a id={`section-bookmark-${mobile?'mobile':'desktop'}-${b.id}`} href={bookmarkHref(b,snapshot)} aria-current={active?'true':undefined} onClick={e=>{if(e.button!==0||e.metaKey||e.ctrlKey||e.shiftKey||e.altKey)return;e.preventDefault();navigate(bookmarkHref(b,snapshot),{bookmarkJump:true});onJump?.();}}>
      <span className="section-bookmarks-excerpt">{b.excerpt||b.section_title}</span>
      {b.note&&<span className="section-bookmarks-note">备注：{b.note}</span>}
      <span className="section-bookmarks-meta">{b.is_current_revision?<span>{b.revision_id===revision?`第 ${index+1} 段`:`第 ${b.revision_number} 版正文`}</span>:<span className="old">建在第 {b.revision_number} 版正文</span>} · <time dateTime={new Date(b.created_at_ms).toISOString()}>{bookmarkTime(b.created_at_ms)}</time></span>
     </a>
     <ActionMenu label="书签操作：编辑备注、删除" disabled={bookmarks.busy} disabledReason="正在处理，请稍候"><Button onClick={e=>bookmarks.edit(b,e.currentTarget.closest('li')?.querySelector<HTMLButtonElement>('button[aria-haspopup="menu"]')??null)}>编辑备注</Button><Button onClick={e=>{const source=e.currentTarget.closest('li')?.querySelector<HTMLElement>('button[aria-haspopup="menu"]')??null,intent=focusIntent(source);void bookmarks.remove(b.id).then(removed=>{requestAnimationFrame(()=>{if(removed&&intent.eligible()){const target=container.current?.querySelector<HTMLElement>('.section-bookmarks-add');if(reachable(target))target?.focus({preventScroll:true});}intent.release();});});}}>删除书签</Button></ActionMenu>
    </li>;
   })}</ul>
   <a className="section-bookmarks-all" href="/bookmarks">查看全部书签 ›</a>
  </div>
  {mobile&&<div className="section-bookmarks-foot">{add}</div>}
 </div>;
}
export function BookmarkNoteSheet({bookmarks}:{bookmarks:SectionBookmarkState}){
 const editor=bookmarks.editor;
 return <Sheet className="section-bookmarks-note-sheet" open={!!editor} title={editor?.created?'书签已添加':'编辑备注'} subtitle={editor?`建在第 ${editor.bookmark.revision_number} 版正文`:undefined} closeDisabled={bookmarks.busy} onClose={bookmarks.closeEditor} returnFocus={()=>editor?.source??null} fallbackFocus={()=>document.querySelector('.section-bookmarks-sheet[open] .section-bookmarks-add,button[aria-label="添加书签"]')}>
  {bookmarks.error&&<p role="alert">{bookmarks.error}</p>}
  <form onSubmit={e=>{e.preventDefault();void bookmarks.saveNote();}}><label>备注<textarea aria-label="备注" data-initial-focus maxLength={500} disabled={bookmarks.busy} value={editor?.value??''} onChange={e=>bookmarks.setNote(e.target.value)}/></label><Button variant="primary" type="submit" disabled={bookmarks.busy}>{bookmarks.busy?'正在保存…':'保存备注'}</Button></form>
 </Sheet>;
}
