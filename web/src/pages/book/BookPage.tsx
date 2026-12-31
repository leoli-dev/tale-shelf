import type {RouteProps} from '../../routes';
import {openingPoint} from "../../features/tts/generationGesture";
import {navigationVisit} from '../../features/navigation/navigation';
import {usePageTrail} from '../../features/navigation/TrailProvider';
import {useQueue} from '../../features/queue/QueueProvider';
import {BatchGenerateSheet,type BatchScope} from '../../features/tts/BatchGenerateSheet';
import {SelectionBar} from './SelectionBar';
import {exclusions} from '../../features/tts/batch-copy';
import {usePlayer} from "../../features/player/PlayerProvider";
import {ResumeCard} from "../../features/library/ResumeCard";
import {ReorderBar} from "./ReorderBar";

import '../../ui/Form.css';
import { useEffect,useLayoutEffect,useMemo,useRef,useState,type FormEvent } from 'react';
import { createPortal,flushSync } from 'react-dom';
import { ApiError } from '../../api/client';
import { NotFound } from '../../ui/NotFound';
import { Button } from '../../ui/Button';
import { Ambient } from '../../ui/Ambient';
import { Icon } from '../../ui/Icon';
import { BookCover } from '../../ui/BookCover';
import { Banner } from '../../ui/Banner';
import { Sheet } from '../../ui/Sheet';
import { ConfirmDialog } from '../../ui/ConfirmDialog';
import { ActionMenu } from '../../ui/ActionMenu';
import { ChapterRow } from './ChapterRow';
import { SectionDownloads } from './SectionDownloads';
import { SectionRow } from './SectionRow';
import { SectionList, useSectionWindow } from './SectionList';
import { useReorder,type GestureOwner } from '../../features/reorder/useReorder';
import { move,reorder as arrange,type Group } from '../../features/reorder/order';
import { book,json,message,navigate,type Api,type Book,type Chapter,type Section } from '../../features/library/data';
import './BookPage.css';
import {refreshedRemoval,removalChanged,type Removal} from '../../features/library/removal';
type Editor={kind:'book'|'chapter'|'section'|'add';chapter?:Chapter;section?:Section};
// Use the versions in the successful response for undo, never a refreshed
// snapshot: a remote edit must make the inverse write fail its precondition.
async function writeSectionOrder(api:Api,snapshot:Book,id:string,groups:Group[]){
 const source=snapshot.chapters.find(c=>c.sections.some(s=>s.id===id)),destination=groups.find(g=>g.items.includes(id)),to=snapshot.chapters.find(c=>c.id===destination?.id);
 if(!source||!destination||!to)throw Error('目录已更新，请重新操作。');
 return source.id===to.id?api.request('/chapters/{chapter_id}/section-order',{method:'PUT',pathParams:{chapter_id:source.id},...json({section_ids:destination.items},source.version)}):api.request('/sections/{id}/move',{method:'POST',pathParams:{id},query:{expected_chapter_id:source.id},...json({target_chapter_id:to.id,target_chapter_version:to.version,position:destination.items.indexOf(id)},source.version)});
}
export function BookPage({api,headerActions,params,onNotFound,bookPreview}:Pick<RouteProps,'api'|'headerActions'|'params'|'onNotFound'|'bookPreview'>) {
 const player=usePlayer(),queue=useQueue();
 const[mode,setMode]=useState<'browse'|'select'|'reorder'>('browse'),[selected,setSelected]=useState<Set<string>>(new Set()),[batchScope,setBatchScope]=useState<{scope:BatchScope;opening?:ReturnType<typeof openingPoint>}|null>(null),[batchNotice,setBatchNotice]=useState('');
 const selecting=mode==='select',reordering=mode==='reorder';
 function setSelecting(next:boolean){setMode(next?'select':'browse');}
 const modeOpener=useRef<HTMLElement|null>(null),modeOpenerChapter=useRef<string|null>(null);
 function enterMode(next:'select'|'reorder',event:React.MouseEvent){if(mutation.current)return;if(next==='reorder'){continuationAllowed.current=false;publication.current++;directoryReads.current++;}modeOpener.current=event.currentTarget.closest('.action-menu')?.querySelector<HTMLElement>('button[aria-haspopup]')??null;modeOpenerChapter.current=event.currentTarget.closest('[data-chapter-block]')?.id??null;if(next!==mode)setSelected(new Set());setMode(next);}
 const selectButton=useRef<HTMLButtonElement>(null),restoreBatchFocus=useRef(false);
 function exitSelection(){setSelecting(false);setSelected(new Set());requestAnimationFrame(()=>(modeOpener.current??selectButton.current)?.focus());}
 useEffect(()=>{if(!selecting)return;function escape(e:KeyboardEvent){if(e.key==='Escape'&&!e.defaultPrevented&&!document.querySelector('dialog[open]')){e.preventDefault();exitSelection();}}document.addEventListener('keydown',escape);return()=>document.removeEventListener('keydown',escape);},[selecting]);
 useEffect(()=>{setSelecting(false);setSelected(new Set());setBatchScope(null);setBatchNotice('');},[params.bookId]);
 function toggle(ids:string[]){setSelected(previous=>{const next=new Set(previous),all=ids.every(id=>next.has(id));for(const id of ids)if(all)next.delete(id);else next.add(id);return next;});}

 const bookId=params.bookId,anchor=params.chapterId;
 const visit=useRef(navigationVisit());
 const [downloads,setDownloads]=useState<Section>();
 const [value,publishValue]=useState<Book|null>(null),[error,setError]=useState(''),[notice,setNotice]=useState(''),[loading,setLoading]=useState(true),[busy,setBusy]=useState(false),[closed,setClosed]=useState<Set<string>>(new Set()),[editor,setEditor]=useState<Editor|null>(null),[removal,setRemoval]=useState<Removal|null>(null),[moving,setMoving]=useState<{chapter:Chapter;section:Section}|null>(null),[target,setTarget]=useState(''),[position,setPosition]=useState('0'),[stale,setStale]=useState(false),[removalArmed,setRemovalArmed]=useState(false),[announcement,setAnnouncement]=useState('');
 // Show the known cover and title immediately, but wait for a validated
 // directory before exposing rows, edit commands or scroll restoration.
 const [preview] = useState(() => bookPreview?.current ?? null);
 useLayoutEffect(() => {
   if (value && bookPreview) bookPreview.current = value;
 }, [bookPreview, value]);
 const displayBook = value ?? (loading ? preview : null);
 const allSections = useMemo(() => displayBook?.chapters.flatMap(c => c.sections) ?? [], [displayBook]);
 const observeSections = useSectionWindow(allSections.length);
 usePageTrail({bookTitle:displayBook?.title,chapterTitle:displayBook?.chapters.find(c=>c.id===anchor)?.title});
 const mutation=useRef(false),publication=useRef(0),ownership=useRef<GestureOwner['current']>(null);
 const snapshots=useRef(0),writes=useRef(0),writeSettled=useRef<Promise<void>>(Promise.resolve()),directoryReads=useRef(0),continuationAllowed=useRef(true);
 // Every publisher cancels the picked-up draft before replacing its source.
 // Until commit or cancel, its groups and If-Match therefore share one snapshot.
 // Count publication synchronously, before React commits a render.
 function setValue(next:React.SetStateAction<Book|null>){ownership.current?.cancel();snapshots.current++;publishValue(next);}
 const alive=useRef(true),cover=useRef<HTMLInputElement>(null),reads=useRef(0);
 const disabled=busy||loading||stale,disabledReason=stale?'请先重新读取目录':loading?'正在读取目录，请稍候':'正在处理，请稍候';
 useLayoutEffect(()=>{
  if(!restoreBatchFocus.current||batchScope||loading||busy)return;
  const frame=requestAnimationFrame(()=>{
   restoreBatchFocus.current=false;
   const target=selectButton.current;
   if(target&&!target.disabled)target.focus();else document.getElementById('book-search')?.focus();
  });
  return()=>cancelAnimationFrame(frame);
 },[batchScope,loading,busy,stale]);
 const removalOpener=useRef<HTMLElement|null>(null),removalChapter=useRef<string|null>(null),removalSection=useRef<string|null>(null),previousRemoval=useRef<Removal|null>(null),restoreRemovalFocus=useRef(false);
 useLayoutEffect(()=>{
  if(previousRemoval.current&&previousRemoval.current.kind!=='book'&&!removal)restoreRemovalFocus.current=true;
  previousRemoval.current=removal;
  if(removal){restoreRemovalFocus.current=false;return;}
  if(!restoreRemovalFocus.current||busy||loading)return;
  // Sheet closes before this frame. Wait for refreshed rows to be enabled,
  // and never override focus deliberately moved elsewhere during the request.
  const frame=requestAnimationFrame(()=>{
   restoreRemovalFocus.current=false;
   const active=document.activeElement;
   if(active!==document.body&&active!==removalOpener.current&&!active?.closest('dialog:not([open])'))return;
   const block=document.getElementById(`chapter-${removalChapter.current}`);
   const opener=(removalSection.current?block?.querySelector<HTMLElement>(`[data-drop-id="${removalSection.current}"] button[aria-haspopup="menu"]`):null)??block?.querySelector<HTMLElement>('.p0-chapter button[aria-haspopup="menu"]');
   const target=opener?.isConnected&&!opener.matches(':disabled')&&opener.getClientRects().length?opener:document.getElementById('book-search');
   target?.focus();
  });
  return()=>cancelAnimationFrame(frame);
 },[removal,busy,loading]);
 useEffect(()=>()=>{alive.current=false;},[]);
 // A directory fetched across an admitted write has no known server ordering.
 // Wait for its response/publication, then verify with a new GET. Book.version
 // alone cannot order snapshots: chapter and section versions are independent.
 async function fetchDirectory(current:()=>boolean=()=>true,withinWrite=false,validate?:(fresh:Book)=>void):Promise<Book>{
  const epoch=publication.current;
  for(;;){
   if(!alive.current||epoch!==publication.current||!current())throw Error('目录读取已取消。');
   const writing=mutation.current,sequence=writes.current,snapshot=snapshots.current;
   const fresh=book(await api.request('/books/{id}',{pathParams:{id:bookId}}));
   if(!alive.current||epoch!==publication.current||!current())throw Error('目录读取已取消。');
   if(fresh.id!==bookId)throw Error('目录读取失败，请重新读取。');
   if((!withinWrite&&(writing||mutation.current))||sequence!==writes.current||snapshot!==snapshots.current){if(!withinWrite)await writeSettled.current;continue;}
   validate?.(fresh);
   setValue(fresh);return fresh;
  }
 }
 async function readDirectory(current:()=>boolean=()=>true):Promise<Book>{const serial=++directoryReads.current;return fetchDirectory(()=>continuationAllowed.current&&current()&&serial===directoryReads.current);}
 async function load(invalidate=true){
  if(invalidate)publication.current++;
  const epoch=publication.current,serial=++reads.current,current=()=>alive.current&&epoch===publication.current&&serial===reads.current;
  setLoading(true);
  try{
   const b=await fetchDirectory(current,!invalidate&&mutation.current,b=>{
    const query=new URLSearchParams(location.search),sectionId=query.get('section'),action=query.get('action'),actionTarget=sectionId&&['rename','move','delete'].includes(action??'');
    if(anchor&&!b.chapters.some(c=>c.id===anchor)||actionTarget&&!b.chapters.some(c=>(!anchor||c.id===anchor)&&c.sections.some(s=>s.id===sectionId)))throw new ApiError('http','找不到这个页面',404);
   });
   if(current()){setError('');setStale(false);}return b;
  }catch(e){if(current()){setStale(true);setError(e instanceof ApiError&&e.status===404?'找不到这个页面':message(e));if(e instanceof ApiError&&e.status===404){setValue(null);onNotFound?.();}}return null;}
  finally{if(alive.current&&serial===reads.current)setLoading(false);}
 }
 function admitWrite(){mutation.current=true;writes.current++;let settle!:()=>void;writeSettled.current=new Promise<void>(resolve=>{settle=resolve;});return ()=>{mutation.current=false;settle();};}
 useEffect(()=>{void load();},[api,bookId]);
 useEffect(()=>{if(!value)return;const query=new URLSearchParams(location.search),sid=query.get('section'),action=query.get('action');const chapter=value.chapters.find(c=>c.sections.some(s=>s.id===sid)),section=chapter?.sections.find(s=>s.id===sid);if(!chapter||!section)return;if(action==='rename')setEditor({kind:'section',chapter,section});if(action==='move'){setMoving({chapter,section});setTarget(chapter.id);setPosition('0');}if(action==='delete')openRemoval({kind:'section',chapter,section});},[Boolean(value)]);
 useEffect(()=>{if(!value||!anchor)return;setClosed(previous=>{const next=new Set(previous);next.delete(anchor);return next;});if(visit.current.kind==='pop')return;const frame=requestAnimationFrame(()=>{if(navigationVisit().id!==visit.current.id)return;const heading=document.querySelector<HTMLElement>(`#chapter-${anchor} h2`);heading?.focus({preventScroll:true});const block=document.getElementById(`chapter-${anchor}`),header=document.querySelector('.p0-header');if(block&&header)window.scrollBy({top:block.getBoundingClientRect().top-header.getBoundingClientRect().bottom-8,behavior:'instant'});});return()=>cancelAnimationFrame(frame);},[Boolean(value),anchor]);
 async function run(action:()=>Promise<unknown>,done?:(response:unknown)=>void,refresh=true,completed?:{id:string;chapter:string}):Promise<boolean>{if(disabled||mutation.current)return false;const settle=admitWrite();let epoch=publication.current;const current=()=>alive.current&&epoch===publication.current;setBusy(true);setError('');setNotice('');try{const response=await action();if(!current())return false;const query=new URLSearchParams(location.search);if(completed&&query.get('section')===completed.id&&['rename','move','delete'].includes(query.get('action')??'')){navigate(location.pathname,{replace:true});epoch=publication.current;done?.(response);setStale(true);const hasDirectory=response&&typeof response==='object'&&'chapters' in response;const fresh=hasDirectory?book(response):await fetchDirectory(current,true);if(!current())return true;if(hasDirectory)setValue(fresh);setStale(false);const destination=fresh.chapters.find(c=>c.sections.some(s=>s.id===completed.id))??fresh.chapters.find(c=>c.id===completed.chapter);navigate(destination?`/books/${bookId}/chapters/${destination.id}`:`/books/${bookId}`,{replace:true});return true;}if(response&&typeof response==='object'&&'chapters' in response)setValue(book(response));else if(refresh){await load(false);if(!current())return false;}done?.(response);return true;}catch(e){if(!current())return false;if(e instanceof ApiError&&e.status===412){const refreshed=await load(false);if(!current())return false;setNotice(refreshed?'目录已在别处更新，已刷新为最新顺序。请重新操作一次。':'目录未能刷新，已暂停目录操作。请重新读取。');setEditor(null);setRemoval(null);setMoving(null);}else setError(message(e));return false;}finally{settle();if(alive.current)setBusy(false);}}
 async function chapterOrder(id:string,groups:Group[]):Promise<boolean>{if(!value||!groups[0]||!value.chapters.some(c=>c.id===id))return false;const before=value;return run(async()=>{const response=await api.request('/books/{book_id}/chapter-order',{method:'PUT',pathParams:{book_id:bookId},...json({chapter_ids:groups[0].items},value.version)});return response;},response=>setUndo({id,kind:'chapter',before,after:book(response)}));}
 async function sectionOrder(id:string,groups:Group[]):Promise<boolean>{const destination=groups.find(g=>g.items.includes(id));if(!value||!destination||!value.chapters.some(c=>c.id===destination.id))return false;const before=value;return run(async()=>{const response=await writeSectionOrder(api,before,id,groups);return response;},response=>setUndo({id,kind:'section',before,after:book(response)}),true,{id,chapter:destination.id});}
 const [undo,setUndo]=useState<{id:string;kind:'chapter'|'section';before:Book;after:Book}|null>(null);
 async function undoLast(){if(!undo||disabled)return;const last=undo;let expired=false;const saved=await run(async()=>{try{return await (last.kind==='chapter'?api.request('/books/{book_id}/chapter-order',{method:'PUT',pathParams:{book_id:bookId},...json({chapter_ids:last.before.chapters.map(c=>c.id)},last.after.version)}):writeSectionOrder(api,last.after,last.id,last.before.chapters.map(c=>({id:c.id,items:c.sections.map(s=>s.id)}))));}catch(e){expired=e instanceof ApiError&&e.status===412;throw e;}});if(saved||expired)setUndo(current=>current===last?null:current);}
 const sectionById = useMemo(() => new Map(allSections.map(section => [section.id, section])), [allSections]);
 const sectionGroups = useMemo(() => reordering && value
   ? value.chapters.map(c => ({id:c.id, items:c.sections.map(s => s.id)})) : [], [reordering, value]);
 const chapters=useReorder({ownership,groups:[{id:'chapters',items:value?.chapters.map(c=>c.id)??[]}],disabled:disabled||!reordering,disabledReason,onAnnouncement:setAnnouncement,onCommit:chapterOrder,unit:'章',label:id=>value?.chapters.find(c=>c.id===id)?.title??''});
 const sections=useReorder({ownership,onPreviewGroup:id=>setClosed(previous=>{if(!previous.has(id))return previous;const next=new Set(previous);next.delete(id);return next;}),groups:sectionGroups,disabled:disabled||!reordering,disabledReason,onAnnouncement:setAnnouncement,groupName:id=>value?.chapters.find(c=>c.id===id)?.title??'目标章',onCommit:sectionOrder,unit:'节',label:id=>sectionById.get(id)?.title??''});
 function exitReorder(){if(busy||mutation.current)return;continuationAllowed.current=true;publication.current++;directoryReads.current++;chapters.cancel(false,false);sections.cancel(false,false);setAnnouncement("");setMode('browse');setUndo(null);requestAnimationFrame(()=>{const opener=modeOpener.current?.isConnected?modeOpener.current:modeOpenerChapter.current?document.getElementById(modeOpenerChapter.current)?.querySelector<HTMLElement>('.p0-chapter button[aria-haspopup]'):null;const target=[opener,selectButton.current,document.getElementById('book-search')].find(n=>n?.isConnected&&!n.matches(':disabled')&&n.getClientRects().length);target?.focus();});}
 useEffect(()=>{const leave=()=>{continuationAllowed.current=true;publication.current++;reads.current++;setMode('browse');setUndo(null);setSelected(new Set());};window.addEventListener('taleshelf:before-navigate',leave);return()=>window.removeEventListener('taleshelf:before-navigate',leave);},[]);
 useEffect(()=>{if(!reordering)return;function escape(e:KeyboardEvent){if(e.key==='Escape'&&!e.defaultPrevented&&!document.querySelector('dialog[open]')&&!chapters.active&&!sections.active&&!busy){e.preventDefault();exitReorder();}}window.addEventListener('keydown',escape);return()=>window.removeEventListener('keydown',escape);},[reordering,chapters.active,sections.active,busy]);
 async function save(e:FormEvent<HTMLFormElement>){e.preventDefault();if(!editor||!value)return;const data=new FormData(e.currentTarget),title=data.get('title');if(editor.kind==='book')await run(()=>api.request('/books/{id}',{method:'PATCH',pathParams:{id:bookId},...json({title,author:data.get('author')},value.version)}),()=>setEditor(null));else if(editor.kind==='add')await run(()=>api.request('/books/{book_id}/chapters',{method:'POST',pathParams:{book_id:bookId},...json({title},value.version)}),()=>setEditor(null));else {const section=editor.section,chapter=editor.chapter!;await run(()=>api.request(section?'/sections/{id}':'/chapters/{id}',{method:'PATCH',pathParams:{id:section?.id??chapter.id},...json({title},section?.version??chapter.version)}),()=>setEditor(null),true,section?{id:section.id,chapter:chapter.id}:undefined);}}
 // Reader action URLs assert section containment. Drop that assertion before
 // publishing a missing/moved target, so refresh and focus have a valid route.
 function unavailableRemoval(r:Removal,fresh:Book,notice:string){
  const query=new URLSearchParams(location.search),fromReader=r.kind==='section'&&query.get('section')===r.section!.id&&query.get('action')==='delete';
  if(fromReader){const destination=fresh.chapters.find(c=>c.sections.some(s=>s.id===r.section!.id))??fresh.chapters.find(c=>c.id===r.chapter!.id);flushSync(()=>{setValue(fresh);setRemoval(null);setNotice(notice);navigate(destination?`/books/${bookId}/chapters/${destination.id}`:`/books/${bookId}`,{replace:true});});}
  else{setValue(fresh);setRemoval(null);setNotice(notice);}
 }
 const removalReads=useRef(0);
 function closeRemoval(){removalReads.current++;setRemoval(null);setRemovalArmed(false);setBusy(false);}
 async function refreshRemoval(r:Removal){
  if(r.kind==='book')return;
  const epoch=publication.current,serial=++removalReads.current,current=()=>alive.current&&epoch===publication.current&&serial===removalReads.current;
  setBusy(true);setRemovalArmed(false);setError('');
  try{
   const fresh=await fetchDirectory(current),next=refreshedRemoval(r,fresh);
   if(!current())return;
   if(!next){unavailableRemoval(r,fresh,r.kind==='chapter'?'这一章已不存在，目录已刷新。':'这一节已不存在或已移动，目录已刷新。');return;}
   setRemoval(next);
   if(removalChanged(r,next))setError(r.kind==='chapter'?'这一章已更新，请核对名称、节数和音频数量后重新确认。':'这一节已更新，请核对名称和音频数量后重新确认。');else setRemovalArmed(true);
  }catch{if(current())setError(r.kind==='chapter'?'无法读取这一章，未执行删除，请重新读取。':'无法读取这一节，未执行删除，请重新读取。');}
  finally{if(alive.current&&serial===removalReads.current)setBusy(false);}
 }
 function openRemoval(r:Removal){if(r.kind!=='book'){removalChapter.current=r.chapter!.id;removalSection.current=r.section?.id??null;const block=document.getElementById(`chapter-${r.chapter!.id}`);removalOpener.current=(r.section?block?.querySelector<HTMLElement>(`[data-drop-id="${r.section.id}"] button[aria-haspopup="menu"]`):block?.querySelector<HTMLElement>('.p0-chapter button[aria-haspopup="menu"]'))??null;}setRemoval(r);setRemovalArmed(r.kind==='book');setError('');if(r.kind!=='book')void refreshRemoval(r);}
 // Anchored success commits the destination and closes the modal before handing
 // focus restoration to the router's next frame; the inert source cannot win.
 // Publish confirmed removals before reloading so saved reading targets cannot
 // remain actionable while the refreshed directory is in flight.
 async function remove(){
  if(!value||!removal||busy||mutation.current)return;
  const r=removal;
  if(r.kind==='chapter'){
   if(!removalArmed)return;
   const epoch=publication.current,current=()=>alive.current&&epoch===publication.current,settle=admitWrite();
   setBusy(true);setRemovalArmed(false);
   try{
    const fresh=await fetchDirectory(current,true),chapter=fresh.chapters.find(c=>c.id===r.chapter!.id);
    if(!current())return;
    if(!chapter){setRemoval(null);setNotice('这一章已不存在，目录已刷新。');return;}
    if(removalChanged(r,{...r,chapter})){setRemoval({...r,chapter});setError('这一章已更新，请核对名称、节数和音频数量后重新确认。');return;}
    await api.request('/chapters/{id}',{method:'DELETE',pathParams:{id:chapter.id},headers:{'If-Match':`"${fresh.version}"`}});
    player.forgetSections(chapter.sections.map(s=>s.id),bookId);
    if(!current())return;
    setValue(previous=>previous&&({...previous,chapters:previous.chapters.filter(c=>c.id!==chapter.id)}));
    if(anchor===chapter.id){flushSync(()=>{setRemoval(null);navigate(`/books/${bookId}`,{replace:true});});}
    else{setRemoval(null);await load(false);}
   }catch{if(current()){setError('无法确认删除结果，请重新读取目录。');setRemovalArmed(false);}}
   finally{settle();if(alive.current)setBusy(false);}
   return;
  }
  if(r.kind==='book')await run(()=>api.request('/books/{id}',{method:'DELETE',pathParams:{id:bookId},headers:{'If-Match':`"${value.version}"`}}),()=>{player.forgetBook(bookId);navigate('/trash');},false);
  else{
   if(!removalArmed)return;
   const epoch=publication.current,current=()=>alive.current&&epoch===publication.current;
   await run(async()=>{
    setRemovalArmed(false);
    const fresh=await fetchDirectory(current,true),next=refreshedRemoval(r,fresh);
    if(!next){unavailableRemoval(r,fresh,'这一节已不存在或已移动，目录已刷新。');throw Error('这一节已不存在或已移动，目录已刷新。');}
    if(removalChanged(r,next)){setRemoval(next);throw Error('这一节已更新，请核对名称和音频数量后重新确认。');}
    await api.request('/sections/{id}',{method:'DELETE',pathParams:{id:r.section!.id},query:{expected_chapter_id:r.chapter!.id},headers:{'If-Match':`"${next.chapter!.version}"`}});
    player.forgetSections([r.section!.id],bookId);
    if(current())setValue(previous=>previous&&({...previous,chapters:previous.chapters.map(c=>({...c,sections:c.sections.filter(s=>s.id!==r.section!.id)}))}));
   },()=>setRemoval(null),true,{id:r.section!.id,chapter:r.chapter!.id});
  }
 }
 async function upload(file:File){if(!value)return;const form=new FormData();form.set('image',file);await run(()=>api.request('/books/{id}/cover',{method:'PUT',pathParams:{id:bookId},headers:{'If-Match':`"${value.version}"`},body:form}));}
 function shiftChapter(c:Chapter,delta:number){if(!value)return;void chapterOrder(c.id,[{id:'chapters',items:arrange(value.chapters.map(c=>c.id),c.id,value.chapters.indexOf(c)+delta)}]);}
 function shiftSection(c:Chapter,s:Section,delta:number){if(!value)return;void sectionOrder(s.id,move(value.chapters.map(c=>({id:c.id,items:c.sections.map(s=>s.id)})),s.id,c.id,c.sections.indexOf(s)+delta));}
 if (!value && error === '找不到这个页面') return <NotFound />;
 const bookMenu = value
   ? <ActionMenu label="书的操作" disabled={disabled} disabledReason={disabledReason}>
       <Button onClick={() => setEditor({kind:'book'})}>编辑书名和作者</Button>
       <Button onClick={() => cover.current?.click()}>更换封面</Button>
       <Button disabled={!value.cover_url} title={!value.cover_url ? '还没有封面' : undefined}
         onClick={() => void run(() => api.request('/books/{id}/cover', {
           method:'DELETE', pathParams:{id:bookId}, headers:{'If-Match':`"${value.version}"`},
         }))}>移除封面</Button>
       <Button onClick={() => openRemoval({kind:'book'})}>删除书</Button>
     </ActionMenu>
   : <ActionMenu label="书的操作" disabled disabledReason={disabledReason}>{null}</ActionMenu>;
 const header = headerActions ? createPortal(<>
   <a id="book-search" className="ts-button ts-icon" aria-label="搜索书库" href="/library?search=1">
     <Icon name="search" />
   </a>
   {bookMenu}
 </>, headerActions, 'book-actions') : bookMenu;
 const shell = displayBook?.cover_url ? document.querySelector('.p0-app') : null;
 const ambient = displayBook?.cover_url && shell && createPortal(<Ambient src={displayBook.cover_url} />, shell, 'book-ambient');
 const hero = displayBook && (
   <section key="book-hero" className="p0-bookhero">
     <BookCover variant="shelf" title={displayBook.title} src={displayBook.cover_url ?? undefined} />
     <div>
       <h1>{displayBook.title}</h1>
       <div className="p0-meta">
         <span>{displayBook.author}</span>
         <span>{displayBook.chapters.length} 章　{allSections.length} 节</span>
         <span>{allSections.reduce((n,s)=>n+s.char_count,0).toLocaleString()} 字</span>
         <span>{allSections.filter(s=>s.audio.rendition_count>0).length} 节有音频</span>
       </div>
       {value && (
         <div className="p0-actions" hidden={reordering}>
           {!reordering && <>
             <ResumeCard api={api} book={value} readDirectory={readDirectory} />
             <Button disabled={disabled} onClick={event => setBatchScope({opening:openingPoint(event), scope:{kind:'book'}})}>
               <Icon name="wave" />批量生成
             </Button>
           </>}
           <ActionMenu text="更多" triggerRef={selectButton} label="更多：选择节、添加章、导入文件夹到本书、调整顺序"
             disabled={disabled || reordering} disabledReason={reordering ? '请先完成调整顺序' : disabledReason}>
             <Button onClick={e => enterMode('select', e)}>选择节</Button>
             <Button onClick={() => setEditor({kind:'add'})}>添加章</Button>
             <a href={`/import/new?book=${bookId}`}>导入文件夹到本书</a>
             <Button onClick={e => enterMode('reorder', e)}>调整顺序</Button>
           </ActionMenu>
         </div>
       )}
     </div>
   </section>
 );
 if (!value) return (
   <div className="book-preview" aria-busy={loading}>
     {ambient}
     {header}
     {hero}
     {error ? <Banner kind="warn">{error}<Button onClick={()=>void load()}>重新加载</Button>
       <a href="/library">返回我的书库</a></Banner>
       : <p role="status" className="route-loading">正在加载…</p>}
   </div>
 );
 const orderedChapters = chapters.preview?.[0].items.flatMap(id => value.chapters.find(c => c.id === id) ?? []) ?? value.chapters;
 const removeTitle=removal?.section?.title??removal?.chapter?.title??value.title;
 return <div className="book-page">
  {downloads&&<SectionDownloads api={api} section={downloads} close={()=>setDownloads(undefined)}/>}
  {ambient}
  {header}
  <input ref={cover} tabIndex={-1} disabled={disabled} className="book-file" type="file" accept="image/png,image/jpeg,image/webp" aria-label="选择封面" onChange={e=>{const file=e.target.files?.[0];if(file)void upload(file);e.target.value='';}}/>{notice&&<Banner icon="refresh">{notice}</Banner>}{error&&<Banner kind="warn">{error}<Button onClick={()=>void load()}>重新加载</Button></Banner>}{loading&&<p role="status">正在刷新…</p>}
  {hero}
  {reordering&&<ReorderBar busy={disabled} picked={!!chapters.active||!!sections.active} canUndo={!!undo} onUndo={()=>void undoLast()} onDone={exitReorder}/>}{batchNotice&&<div className="book-batch-success"><Banner icon="check"><div className="book-batch-message"><span>{batchNotice}</span><a href="/queue">查看生成队列</a></div></Banner></div>}<p id="reorder-help" className="sr">Enter 或空格拿起，方向键移动，Enter 放下，Esc 取消。</p>{value.chapters.length>0&&<div className="book-contents-heading directory-heading"><h2>目录</h2><span className="directory-count">{value.chapters.length} 章</span>{!reordering&&!selecting&&<Button disabled={disabled} onClick={()=>setEditor({kind:'add'})}><Icon name="plus"/>添加章</Button>}</div>}
  <ol className={`p0-tree ${reordering?'book-tree-reorder':selecting?'book-tree-select':'book-tree-browse'}`} aria-label="目录">
   {orderedChapters.map((c, chapterIndex) => {
    const shown = sections.preview?.find(g => g.id === c.id)?.items.flatMap(id => sectionById.get(id) ?? []) ?? c.sections;
    return (
     <li key={c.id} data-chapter-block data-drop-group="chapters" data-drop-id={c.id} id={`chapter-${c.id}`}>
      <ChapterRow reordering={reordering} chapter={{...c,sections:shown}} expanded={!closed.has(c.id)} busy={disabled} reorder={chapters}
       selection={selecting ? {count:c.sections.filter(s => selected.has(s.id)).length, toggle:() => toggle(c.sections.map(s => s.id))} : undefined}
       onToggle={() => setClosed(previous => {
        const next = new Set(previous);
        if (next.has(c.id)) next.delete(c.id);
        else next.add(c.id);
        return next;
       })}
       menu={<ActionMenu label={`${c.title} 的操作`} disabled={disabled} disabledReason={disabledReason}>
        <Button onClick={e => enterMode('reorder',e)}>调整顺序</Button>
        <Button onClick={event => setBatchScope({opening:openingPoint(event),scope:{kind:'chapter',chapter_id:c.id}})}>生成本章</Button>
        <Button onClick={() => setEditor({kind:'chapter',chapter:c})}>改名</Button>
        <a href={`/books/${bookId}/chapters/${c.id}/add?mode=txt`}>添加一节（TXT）</a>
        <a href={`/books/${bookId}/chapters/${c.id}/add?mode=paste`}>添加一节（粘贴）</a>
        <Button disabled={chapterIndex===0} title={chapterIndex===0?'已经在最前面':undefined} onClick={() => shiftChapter(c,-1)}>上移</Button>
        <Button disabled={chapterIndex===value.chapters.length-1} title={chapterIndex===value.chapters.length-1?'已经在最后面':undefined} onClick={() => shiftChapter(c,1)}>下移</Button>
        <Button onClick={() => openRemoval({kind:'chapter',chapter:c})}>删除这一章</Button>
       </ActionMenu>} />
      {!closed.has(c.id) && <div data-drop-group={c.id}>
       {shown.length ? <SectionList sections={shown} observe={observeSections} first={chapterIndex===0}
        pinned={reordering ? sections.lastPicked : null} renderRow={(s,i,compact) => (
        <SectionRow key={s.id} compact={compact} section={s} index={i} total={shown.length} bookId={bookId} chapterId={c.id}
         reordering={reordering} busy={disabled} reorder={sections} dropAfter={shown[i+1]?.id===sections.active}
         selection={selecting ? {checked:selected.has(s.id), toggle:() => toggle([s.id])} : undefined}
         menu={!compact && !selecting && !reordering && <ActionMenu label={`${s.title} 的操作`} disabled={disabled} disabledReason={disabledReason}>
          {s.audio.rendition_count>0 && <Button onClick={() => setDownloads(s)}>下载音频</Button>}
          <Button onClick={() => setEditor({kind:'section',chapter:c,section:s})}>改名</Button>
          <Button onClick={() => {setMoving({chapter:c,section:s});setTarget(c.id);setPosition('0');}}>移动到…</Button>
          <Button disabled={i===0} title={i===0?'已经在最前面':undefined} onClick={() => shiftSection(c,s,-1)}>上移</Button>
          <Button disabled={i===c.sections.length-1} title={i===c.sections.length-1?'已经在最后面':undefined} onClick={() => shiftSection(c,s,1)}>下移</Button>
          <Button onClick={() => openRemoval({kind:'section',chapter:c,section:s})}>删除这一节</Button>
         </ActionMenu>} />
       )} /> : <p className="p0-empty">这一章还没有节。<a href={`/books/${bookId}/chapters/${c.id}/add`}>添加一节</a></p>}
      </div>}
     </li>
    );
   })}
  </ol>
  {!value.chapters.length&&<p className="p0-empty">这本书还没有章。<Button onClick={()=>setEditor({kind:'add'})}><Icon name="plus"/>&nbsp;添加章</Button></p>}<p role="status" className="p0-live">{announcement}</p>

 {selecting&&(
  <SelectionBar sections={allSections.filter(section=>selected.has(section.id))}
   onCancel={exitSelection}
   onGenerate={event=>setBatchScope({opening:openingPoint(event),scope:{kind:'sections',section_ids:[...selected]}})}/>
 )}
 {batchScope&&(
  <BatchGenerateSheet api={api} book={value} initialScope={batchScope.scope} opening={batchScope.opening}
   selectedIds={allSections.filter(section=>selected.has(section.id)).map(section=>section.id)}
   onClose={()=>setBatchScope(null)}
   onReselect={()=>{setBatchScope(null);setSelecting(true);}}
   onQueued={result=>{
    setBatchScope(null);setSelecting(false);setSelected(new Set());
    const detail=exclusions(result);
    const split=result.chunks&&result.chunks>1?`（已分 ${result.chunks} 批写入）`:'';
    setBatchNotice('已为 '+result.queued+' 节加入生成队列'+split+'。'+detail+(detail?'。':''));
    restoreBatchFocus.current=true;
    void queue.refresh();void load();
   }}/>
 )}
 <Sheet open={!!editor} onClose={()=>setEditor(null)} closeDisabled={busy} title={editor?.kind==='book'?'编辑书名和作者':editor?.kind==='add'?'添加章':'改名'}><form className="library-form" key={`${editor?.kind}-${editor?.chapter?.id}-${editor?.section?.id}`} onSubmit={save}><label>{editor?.kind==='book'?'书名':editor?.kind==='section'?'节名':'章名'}<input name="title" data-initial-focus required maxLength={200} defaultValue={editor?.kind==='book'?value.title:editor?.section?.title??editor?.chapter?.title??''} disabled={disabled}/></label>{editor?.kind==='book'&&<label>作者（可选）<input name="author" maxLength={200} defaultValue={value.author} disabled={disabled}/></label>}{error&&<p role="alert">{error}</p>}<div className="library-tools"><Button variant="primary" type="submit" disabled={disabled}>{busy?'正在保存…':'保存'}</Button><Button onClick={()=>setEditor(null)} disabled={disabled}>取消</Button></div></form></Sheet>
 <Sheet open={!!moving} onClose={()=>setMoving(null)} closeDisabled={busy} title="移动到…" subtitle={moving?.section.title} subtitleKind="book"><form className="library-form" onSubmit={e=>{e.preventDefault();if(moving)void sectionOrder(moving.section.id,move(value.chapters.map(c=>({id:c.id,items:c.sections.map(s=>s.id)})),moving.section.id,target,position==='end'?(value.chapters.find(c=>c.id===target)?.sections.filter(s=>s.id!==moving.section.id).length??0):Number(position))).then(saved=>{if(saved)setMoving(null);});}}><label>目标章<select value={target} onChange={e=>{setTarget(e.target.value);setPosition('0');}} disabled={disabled}>{value.chapters.map(c=><option key={c.id} value={c.id}>{c.title}</option>)}</select></label><label>位置<select value={position} onChange={e=>setPosition(e.target.value)} disabled={disabled}><option value="0">开头</option><option value="end">末尾</option>{moving&&value.chapters.find(c=>c.id===target)?.sections.filter(s=>s.id!==moving?.section.id).map((s,i)=><option key={s.id} value={i+1}>「{s.title}」之后</option>)}</select></label>{error&&<p role="alert">{error}</p>}<div className="library-tools"><Button variant="primary" type="submit" disabled={disabled}>{busy?'正在移动…':'移动'}</Button><Button disabled={disabled} onClick={()=>setMoving(null)}>取消</Button></div></form></Sheet>
 <ConfirmDialog open={!!removal} onClose={closeRemoval} onConfirm={()=>void remove()} busy={busy} confirmDisabled={removal?.kind!=='book'&&!removalArmed} disabledReason="请先重新读取并确认删除对象" title={removal?.kind==='book'?'把这本书移到回收站？':removal?.kind==='chapter'?'永久删除这一章？':'永久删除这一节？'} subtitle={removeTitle} label={removal?.kind==='book'?'移到回收站':'永久删除'} danger={removal?.kind!=='book'}><p>{removal?.kind==='book'?`《${value.title}》会移到回收站，可以在回收站恢复。`:removal?.kind==='chapter'?`将永久删除章《${removeTitle}》及其中 ${removal.chapter!.sections.length} 节的全部正文和历史版本，以及 ${removal.chapter!.sections.reduce((n,s)=>n+s.audio.rendition_count,0)} 个音频，无法恢复。`:`将永久删除节《${removeTitle}》的全部正文和历史版本，以及 ${removal?.section?.audio.rendition_count??0} 个音频，无法恢复。`}</p>{removal&&removal.kind!=='book'&&!removalArmed&&<Button disabled={busy} onClick={()=>void refreshRemoval(removal)}>重新读取并确认</Button>}{error&&<p role="alert">{error}</p>}</ConfirmDialog></div>;
}
