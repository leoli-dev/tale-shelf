import {createPortal} from 'react-dom';
import {usePageTrail} from '../../features/navigation/TrailProvider';
import {duration} from "../../features/queue/data";
import {useSectionAudio} from "../../features/tts/useSectionAudio";
import {ReaderDirectory, currentAudioState} from './ReaderDirectory';
import type {RouteProps} from '../../routes';
import type {CSSProperties} from 'react';
import {useEffect,useLayoutEffect,useRef,useState,type ReactNode} from 'react';
import {ReaderTools,BookmarkBanner,useReadingPosition} from '../../features/reading/ReaderTools';
import {getScrollTop,setScrollTop,useMobileScrollLayout} from '../../features/reading/scroll';
import {usePreferences} from '../../features/reading/PreferencesProvider';
import {ApiError} from '../../api/client';
import {Button} from '../../ui/Button';
import {ActionMenu} from '../../ui/ActionMenu';
import {Sheet} from '../../ui/Sheet';
import {ConfirmDialog} from '../../ui/ConfirmDialog';
import {Banner} from '../../ui/Banner';
import {Ambient} from '../../ui/Ambient';
import {Icon} from '../../ui/Icon';
import {NotFound} from '../../ui/NotFound';
import {Segmented} from "../../ui/Segmented";
import {useSectionBookmarks} from "../../features/reading/useSectionBookmarks";
import {SectionBookmarks,BookmarkNoteSheet,BookmarkFeedback} from "../../features/reading/SectionBookmarks";
import {usePreparedSection} from '../../features/player/usePreparedSection';
import {usePlayer} from '../../features/player/PlayerProvider';
import {ReadAlong} from "../../features/reading/ReadAlong";
import {readFollow,saveFollow} from "../../features/reading/read-along-data";
import {clearReadAlongLocate,currentReadAlongLocate,hasPendingReadAlongLocate,navigateToPlayerSection,preserveReadAlongLocate,registerActiveReaderState} from "../../features/reading/read-along-locate";
import {readReaderSnapshot,readerReplacement,clearReaderRecovery,hasReaderRecovery} from '../../features/reading/reader-route';
import {readSnapshot,reconcile,normalizeRevisionText,type Snapshot,type SubmittedWrite} from '../../features/history/snapshot';
import {navigationVisit,type NavigationTransaction} from '../../features/navigation/navigation';
import {detail,json,message,navigate,sectionUrl,type Book,type Revision} from '../../features/library/data';
import {Workspace,DiffBody,HistoryBody,Consequences} from './Workspace';
import './SectionPage.css';
type Mode='edit'|'edit-diff'|'history'|'history-diff'|null;
type SectionProps = Pick<RouteProps, 'api' | 'params' | 'onNotFound' | 'headerActions' | 'readerSidebar' | 'bookPreview'>;
type ReaderView = {path: string; snapshot: Snapshot | null; directory: Book | null};

export function SectionPage({api, params, onNotFound, headerActions, readerSidebar, bookPreview}: SectionProps) {
  const {bookId, chapterId, sectionId: id} = params;
  const url = sectionUrl(bookId, chapterId, id);
  const revision = new URLSearchParams(location.search).get('revision');
  const mobile = useMobileScrollLayout();
  const {prefs, paper} = usePreferences();
  const [contentsOpen, setContentsOpen] = useState(false);
  const [bookmarkSheet, setBookmarkSheet] = useState(false);
  const [follow, setFollow] = useState(readFollow);
  const [sideTab, setSideTab] = useState<'audio' | 'bookmarks'>(() => {
    try { return localStorage.getItem('taleshelf:reader-side') === 'bookmarks' ? 'bookmarks' : 'audio'; }
    catch { return 'audio'; }
  });
  function selectSide(value: 'audio' | 'bookmarks') {
    setSideTab(value);
    try { localStorage.setItem('taleshelf:reader-side', value); } catch {}
  }

  // Keep the directory, but drop the previous section's text before the next paint.
  const [view, setView] = useState<ReaderView>(() => ({
    path: url, snapshot: null, directory: bookPreview?.current ?? null,
  }));
  if (view.path !== url) {
    setView({path: url, snapshot: null, directory: view.directory});
    setContentsOpen(false);
    setBookmarkSheet(false);
  }
  const snapshot = view.path === url ? view.snapshot : null;
  const {directory} = view;
  function setSnapshot(next: Snapshot | null) {
    setView(previous => previous.path !== url || next === previous.snapshot ? previous : {
      path: url, snapshot: next, directory: next?.directory ?? previous.directory,
    });
  }
  useLayoutEffect(() => {
    if (bookPreview && directory) bookPreview.current = directory;
  }, [bookPreview, directory]);

  const section = snapshot?.section;
  const current = section?.current_revision;
  const chapter = directory?.chapters.find(c => c.id === chapterId);
  const row = chapter?.sections.find(s => s.id === id);
  usePageTrail({
    bookTitle: directory?.title,
    chapterTitle: chapter?.title,
    sectionTitle: section?.title ?? row?.title,
  });
  const bookmarks = useSectionBookmarks(api, snapshot, id);
  useEffect(() => setBookmarkSheet(false), [revision]);
  useEffect(() => {
    const media = matchMedia('(min-width:1024px)');
    const change = () => { if (media.matches) setBookmarkSheet(false); };
    media.addEventListener('change', change);
    return () => media.removeEventListener('change', change);
  }, []);
  useEffect(() => { if (!mobile) setContentsOpen(false); }, [mobile]);

  const sectionAudio = useSectionAudio(api, id, bookId, section?.title ?? '', current?.id,
    current?.number ?? 1, sideTab === 'audio', () => selectSide('audio'), current?.char_count,
    snapshot?.body.revision_id === current?.id ? snapshot?.body.text : undefined);
  const liveAudio = currentAudioState(sectionAudio.value);
  const contents = directory && (
    <ReaderDirectory book={directory} chapterId={chapterId} sectionId={id}
      audio={liveAudio !== row?.audio?.state ? liveAudio : undefined} mobile={mobile} />
  );

  return (
    <div className="section-layout" style={{
      '--reader-size': `${prefs.font_size}px`,
      '--reader-line': prefs.line_height,
      '--reader-font': `var(--${prefs.font_family})`,
      '--reader-width': `${{narrow:560, medium:680, wide:840}[prefs.reader_width]}px`,
    } as CSSProperties}>
      {directory?.cover_url && document.querySelector('.p0-app') &&
        createPortal(<Ambient src={directory.cover_url} />, document.querySelector('.p0-app')!)}
      {!mobile && readerSidebar && createPortal(contents, readerSidebar)}
      {headerActions && createPortal(<>
        <div className="reader-pager">
          {section?.prev ? (
            <a className="ts-button ts-icon" href={sectionUrl(bookId, section.prev.chapter_id, section.prev.section_id)}
              aria-label={`上一节：${section.prev.title}`}><Icon name="back" /></a>
          ) : <span />}
          <span>{row && chapter && `${row.position + 1} / ${chapter.sections.length}`}</span>
          {section?.next ? (
            <a className="ts-button ts-icon" href={sectionUrl(bookId, section.next.chapter_id, section.next.section_id)}
              aria-label={`下一节：${section.next.title}`}><Icon name="arrow" /></a>
          ) : <span />}
        </div>
        <div className="reader-controls mobile-bar" role="group" aria-label="阅读工具">
          <Button variant="icon" aria-label="目录" aria-haspopup="dialog" aria-expanded={contentsOpen}
            className="mobile-contents" disabled={!directory} onClick={() => setContentsOpen(true)}>
            <Icon name="list" /><span>目录</span>
          </Button>
          <ReaderTools snapshot={snapshot} bookmarks={bookmarks} />
          <Button className="section-bookmarks-opener" variant="icon" disabled={!snapshot}
            title="本节书签：打开书签列表" aria-label={`本节书签（${bookmarks.items.length}）`}
            onClick={() => setBookmarkSheet(true)}>
            <Icon name="bookmark" /><span className="tool-caption">书签</span>
          </Button>
          <Button variant="icon" aria-label="跟读" aria-pressed={follow} title="跟读：播放时高亮朗读位置"
            onClick={() => setFollow(previous => {saveFollow(!previous); return !previous;})}>
            <Icon name="wave" /><span className="tool-caption">跟读</span>
          </Button>
          {sectionAudio.toggle}
        </div>
        {contentsOpen && mobile && directory && (
          <Sheet open dismissible title="目录" subtitle={directory.title} className="contents-sheet" onClose={() => setContentsOpen(false)}>
            <div onClick={e => {if ((e.target as Element).closest('a')) setContentsOpen(false);}}>{contents}</div>
          </Sheet>
        )}
      </>, headerActions)}
      <div className="section-column" data-paper={prefs.reader_background} style={{
        '--paper': paper.variables['--paper'],
        '--paper-text': paper.variables['--paper-text'],
      } as CSSProperties}>
        <SectionDocument key={url} api={api} params={params} onNotFound={onNotFound}
          headerActions={headerActions} pendingTitle={row?.title} snapshot={snapshot} setSnapshot={setSnapshot}
          bookmarks={bookmarks} bookmarkSheet={bookmarkSheet} sideTab={sideTab}
          sectionAudio={sectionAudio} follow={follow} />
      </div>
      {sectionAudio.sideVisible && (
        <aside className="section-reader-side" aria-label="本节侧栏">
          <div className="section-reader-tabs">
            <Segmented label="本节侧栏" value={sideTab} options={[
              {value:'audio', label:'音频'},
              {value:'bookmarks', label:bookmarks.loaded ? `书签 ${bookmarks.items.length}` : '书签'},
            ]} onChange={selectSide} />
          </div>
          {snapshot && (sideTab === 'audio' ? sectionAudio.contents : <SectionBookmarks bookmarks={bookmarks} snapshot={snapshot} />)}
        </aside>
      )}
      {snapshot && <>
        {sectionAudio.dialogs}
        <Sheet dismissible className="section-bookmarks-sheet" fallbackFocus={() => document.getElementById('main')}
          open={bookmarkSheet} title="本节书签" subtitle={snapshot.section.title} onClose={() => setBookmarkSheet(false)}>
          {bookmarkSheet && <SectionBookmarks bookmarks={bookmarks} snapshot={snapshot} mobile onJump={() => setBookmarkSheet(false)} />}
        </Sheet>
        <BookmarkNoteSheet bookmarks={bookmarks} />
      </>}
    </div>
  );
}

type DocumentProps = Pick<SectionProps, 'api' | 'params' | 'onNotFound' | 'headerActions'> & {
  snapshot: Snapshot | null;
  pendingTitle?: string;
  setSnapshot: (value: Snapshot | null) => void;
  sectionAudio: ReturnType<typeof useSectionAudio>;
  bookmarks: ReturnType<typeof useSectionBookmarks>;
  bookmarkSheet: boolean;
  sideTab: 'audio' | 'bookmarks';
  follow: boolean;
};

// One document owns its reads, unsaved drafts, revision history and navigation guards.
function SectionDocument({api, params, onNotFound, headerActions, pendingTitle, snapshot, setSnapshot,
  sectionAudio, bookmarks, bookmarkSheet, sideTab, follow}: DocumentProps) {
 const [activeParagraph,setActiveParagraph]=useState(0);
 const {bookId,chapterId,sectionId:id}=params,target={bookId,chapterId,id};
 const revision=new URLSearchParams(location.search).get('revision'),url=sectionUrl(bookId,chapterId,id);
 const [error,setError]=useState(''),[notice,setNotice]=useState(''),[missing,setMissing]=useState(false),[busy,setBusy]=useState(false),[mode,setMode]=useState<Mode>(null),[draft,setDraft]=useState(''),[editBase,setEditBase]=useState<Snapshot|null>(null),[versions,setVersions]=useState<Revision[]>([]),[cursor,setCursor]=useState<string|null>(null),[historyBusy,setHistoryBusy]=useState(false),[historyError,setHistoryError]=useState(''),[historyDetail,setHistoryDetail]=useState(false),[comparison,setComparison]=useState<{before:string;after:string}|null>(null),[restore,setRestore]=useState(false),[discard,setDiscard]=useState(false),[conflict,setConflict]=useState<Snapshot|null>(null),[pending,setPending]=useState<SubmittedWrite|null>(null);
 const controller=useRef<AbortController|null>(null),secondary=useRef(new AbortController()),alive=useRef(true),draftRef=useRef(''),leaving=useRef<NavigationTransaction|null>(null),readerView=useRef<{scroll:number;focus:HTMLElement|null}|null>(null),bypass=useRef(false),selectedRoute=useRef(revision);selectedRoute.current=revision;
 const editing=mode==='edit'||mode==='edit-diff',dirty=editing&&draft!==editBase?.body.text;
 const navigationState=useRef({dirty,pending:!!pending,busy});navigationState.current={dirty,pending:!!pending,busy};
 // Equal body IDs can still belong to different requested revision selectors.
 const snapshotSelector=useRef<string|null|undefined>(undefined),failedSelector=useRef<string|null|undefined>(undefined);
 function apply(value:Snapshot,selector=selectedRoute.current){snapshotSelector.current=selector;failedSelector.current=undefined;setSnapshot(value);setError('');setMissing(false);}
 async function load(selected=revision,recoverRoute=false){
  controller.current?.abort();const abort=new AbortController();controller.current=abort;failedSelector.current=undefined;setSnapshot(null);setError('');setMissing(false);
  const readOnlyRoute=recoverRoute&&mode===null&&!navigationState.current.dirty&&!navigationState.current.pending&&!navigationState.current.busy;
  try{
   const value=await (readOnlyRoute?readReaderSnapshot:readSnapshot)(api,target,selected,abort.signal);
   if(abort.signal.aborted||!alive.current)return null;
   if(readOnlyRoute){
    const replacement=readerReplacement(window.history.state,target,value.section.chapter_id,location.search+location.hash);
    if(replacement){
     const previousVisit=navigationVisit().id;
     const locating=hasPendingReadAlongLocate(id,previousVisit);
     window.history.replaceState(replacement.state,'',location.href);
     navigate(replacement.url,{replace:true,preserveView:true,readAlongJump:locating,onCommit:locating?(nextVisit)=>preserveReadAlongLocate(previousVisit,nextVisit,id):undefined});
     return null;
    }
    if(hasReaderRecovery(window.history.state))window.history.replaceState(clearReaderRecovery(window.history.state),'',location.href);
   }
   apply(value,selected);return value;
  }catch(e){if(!abort.signal.aborted&&alive.current){failedSelector.current=selected;setError(message(e));if(e instanceof ApiError&&e.status===404){setMissing(true);if(!editing&&!pending)onNotFound?.();}}return null;}
 }
 function retryReader(){if(hasReaderRecovery(window.history.state))window.history.replaceState(clearReaderRecovery(window.history.state),'',location.href);void load(revision,true);}
 useLayoutEffect(()=>{alive.current=true;secondary.current=new AbortController();return()=>{alive.current=false;secondary.current.abort();};},[api,id]);
 useEffect(()=>{void load(revision,true);return()=>controller.current?.abort();},[api,bookId,chapterId,id,revision]);
 useEffect(()=>{
  const req=currentReadAlongLocate();
  if(!req||req.visitId!==navigationVisit().id||req.sectionId!==id)return;
  if(failedSelector.current===revision&&(missing||(!snapshot&&error))){
   clearReadAlongLocate(req.id);
   if(req.crossPage&&!document.querySelector('dialog[open]'))document.getElementById('main')?.focus({preventScroll:true});
  }
 },[id,revision,missing,snapshot,error]);
 useEffect(()=>{const before=(event:BeforeUnloadEvent)=>{if(navigationState.current.dirty||navigationState.current.pending){event.preventDefault();event.returnValue='';}};const guard=(event:Event)=>{if(!bypass.current&&(navigationState.current.dirty||navigationState.current.pending||navigationState.current.busy)){event.preventDefault();leaving.current=(event as CustomEvent<NavigationTransaction>).detail;setDiscard(true);}};window.addEventListener('beforeunload',before);window.addEventListener('taleshelf:before-navigate',guard);return()=>{window.removeEventListener('beforeunload',before);window.removeEventListener('taleshelf:before-navigate',guard);};},[]);
 function remember(){readerView.current={scroll:getScrollTop(document.querySelector<HTMLElement>('.section-main')),focus:document.querySelector<HTMLElement>('.section-header button[aria-haspopup="menu"]')};}
 function closeWorkspace(){setMode(null);setComparison(null);requestAnimationFrame(()=>{const main=document.querySelector<HTMLElement>('.section-main');if(main)setScrollTop(main,readerView.current?.scroll??0);const focus=readerView.current?.focus?.isConnected?readerView.current.focus:document.querySelector<HTMLElement>('.section-header button[aria-haspopup="menu"]');focus?.focus({preventScroll:true});});}
 function dismissConflict(){setConflict(null);requestAnimationFrame(()=>document.getElementById('section-text')?.focus({preventScroll:true}));}
 function clearDraft(){setDraft('');draftRef.current='';setEditBase(null);setPending(null);setConflict(null);setError('');setRestore(false);}
 function requestClose(){if(busy)return;if(dirty||pending)setDiscard(true);else{clearDraft();closeWorkspace();}}
 function begin(){if(!snapshot||snapshot.body.revision_id!==snapshot.section.current_revision.id)return;remember();setEditBase(snapshot);setDraft(snapshot.body.text);draftRef.current=snapshot.body.text;setMode('edit');setNotice('');setError('');}
 async function latestConflict(){try{const current=await readSnapshot(api,target,null,secondary.current.signal);if(alive.current){setMode('edit');setConflict(current);}}catch(e){if(alive.current)setError(message(e));}}
 function uncertain(e:unknown){return e instanceof ApiError&&(e.kind==='network'||e.kind==='invalid-response'||(e.status??0)>=500);}
 async function save(base=editBase){if(!base||busy||pending)return;const submitted:SubmittedWrite={kind:'edit',baseId:base.body.revision_id,baseNumber:base.body.number,text:normalizeRevisionText(draftRef.current),draftText:draftRef.current};setBusy(true);setError('');try{detail(await api.request('/sections/{id}/revisions',{method:'POST',pathParams:{id},...json({base_revision_id:submitted.baseId,text:submitted.draftText??submitted.text})}));if(!alive.current)return;setConflict(null);setPending(submitted);const value=await load(null);if(value){clearDraft();closeWorkspace();setNotice('正文已保存');bypass.current=true;navigate(url,{replace:true});bypass.current=false;}}catch(e){if(!alive.current)return;if(e instanceof ApiError&&e.status===409)await latestConflict();else if(e instanceof ApiError&&e.status===422&&e.code==='NO_CHANGE')setNotice('内容没有变化');else if(uncertain(e)){setPending(submitted);setError('本次保存结果未确认，请重新读取并核对。你的修改仍保留在编辑框。');}else setError(message(e));}finally{if(alive.current)setBusy(false);}}
 async function readPending(){const submitted=pending;if(!submitted||busy)return;setBusy(true);try{const result=await reconcile(api,target,submitted,secondary.current.signal);if(!alive.current)return;if(result.state==='unknown'){setError('尚未确认本次写入结果，请稍后重新读取；不会重复提交。');return;}setPending(null);setDiscard(false);leaving.current?.cancel();leaving.current=null;setError('');if(result.state==='conflict'){apply(result.current);setRestore(false);if(submitted.kind==='edit')setConflict(result.current);else setError('当前版本与本次恢复不一致，请核对后重新选择。');return;}apply(result.current);setRestore(false);setNotice(`已确认写成第 ${result.candidate!.number} 版`);if(submitted.kind==='edit'&&draftRef.current!==(submitted.draftText??submitted.text)){setEditBase({...result.current,body:result.candidateBody!});setMode('edit');if(result.current.body.revision_id!==result.candidate!.id)setConflict(result.current);setNotice('上次保存已确认，新的修改尚未保存。');bypass.current=true;navigate(url,{replace:true});bypass.current=false;}else{clearDraft();closeWorkspace();bypass.current=true;navigate(url,{replace:true});bypass.current=false;}}catch(e){if(alive.current)setError(message(e));}finally{if(alive.current)setBusy(false);}}
 async function history(more=false){if(historyBusy)return;const signal=secondary.current.signal;setHistoryBusy(true);setHistoryError('');try{const raw=await api.request('/sections/{id}/revisions',{pathParams:{id},query:{limit:'30',...(more&&cursor?{cursor}:{})},signal}) as {items:Revision[];next_cursor:string|null};if(!Array.isArray(raw.items)||!raw.items.every(v=>typeof v.id==='string'&&Number.isSafeInteger(v.number))||(raw.next_cursor!==null&&typeof raw.next_cursor!=='string'))throw new Error('历史读取失败，请重新加载。');if(alive.current&&!signal.aborted){setVersions(previous=>more?[...previous,...raw.items.filter(v=>!previous.some(p=>p.id===v.id))]:raw.items);setCursor(raw.next_cursor);}}catch(e){if(alive.current&&!signal.aborted)setHistoryError(message(e));}finally{if(alive.current&&!signal.aborted)setHistoryBusy(false);}}
 function openHistory(){remember();setNotice('');setMode('history');setHistoryDetail(false);void history();}
 function selectVersion(selected:string){navigate(`${url}?revision=${selected}`,{replace:true});}
 async function compare(){if(!snapshot||busy)return;const selected=revision;setBusy(true);try{const current=await readSnapshot(api,target,null,secondary.current.signal);if(alive.current&&selectedRoute.current===selected){setComparison({before:snapshot.body.text,after:current.body.text});if(!mode)remember();setMode('history-diff');}}catch(e){if(alive.current)setError(message(e));}finally{if(alive.current)setBusy(false);}}
 async function restoreVersion(){if(!snapshot||busy||pending)return;const submitted:SubmittedWrite={kind:'restore',baseId:snapshot.section.current_revision.id,baseNumber:snapshot.section.current_revision.number,text:snapshot.body.text,sourceId:snapshot.body.revision_id,sourceNumber:snapshot.body.number};setBusy(true);setError('');try{const result=detail(await api.request('/sections/{id}/revisions/{revision_id}/restore',{method:'POST',pathParams:{id,revision_id:submitted.sourceId!},...json({base_revision_id:submitted.baseId})}));if(!alive.current)return;setPending(submitted);setRestore(false);const current=await load(null);if(current){setPending(null);closeWorkspace();setNotice(`已写成第 ${result.current_revision.number} 版`);bypass.current=true;navigate(url,{replace:true});bypass.current=false;}}catch(e){if(!alive.current)return;if(uncertain(e)){setPending(submitted);setError('本次恢复结果未确认，请重新读取并核对；不会重复提交。');}else if(e instanceof ApiError&&e.status===404){clearDraft();setSnapshot(null);setMode(null);setMissing(true);onNotFound?.();requestAnimationFrame(()=>document.getElementById("main")?.focus({preventScroll:true}));}else if(e instanceof ApiError&&e.status===409){setRestore(false);await load();setError('这一节已在别处保存了新版本，请核对后再恢复。');}else setError(message(e));}finally{if(alive.current)setBusy(false);}}
 const routeReady=!!snapshot&&snapshot.section.id===id&&snapshotSelector.current===revision;
 useReadingPosition(api,snapshot,!!mode,routeReady);
 const section=snapshot?.section,body=snapshot?.body,directory=snapshot?.directory,old=!!snapshot&&body!.revision_id!==section!.current_revision.id,currentChapter=directory?.chapters.find(c=>c.id===chapterId);
 useLayoutEffect(()=>{
  if(!routeReady||!snapshot)return;
  return registerActiveReaderState({path:url,sectionId:id,selector:snapshotSelector.current??'',revisionId:snapshot.body.revision_id,isCurrent:!old});
 },[routeReady,snapshot,url,id,old,revision]);
 const player=usePlayer();
 const visitId=navigationVisit().id;
 useLayoutEffect(()=>{
  if(!follow||!routeReady||old||mode||!body)return;
  // An expanded player can keep playing over the reader. Leave other dialogs
  // (including unsaved bookmark edits) and newer navigation alone.
  return player.onAutoAdvance(from=>{
   if(from.sectionId!==id||from.revisionId!==body.revision_id||
      navigationVisit().id!==visitId||location.pathname!==url||document.querySelector('dialog[open]:not(.player-full)'))return;
   const live=player.snapshot(),track=live.queue[live.index];
   if(live.book?.id!==bookId||live.phase!=='playing'||!track||!live.rendition||live.error)return;
   navigateToPlayerSection({bookId,chapterId:track.chapterId,sectionId:track.id,renditionId:live.rendition.id},player.snapshot);
  });
 },[player,follow,routeReady,old,mode,body,id,bookId,url,visitId]);
 const prepareId=routeReady&&!old&&!mode&&sectionAudio.value?.section_id===id&&sectionAudio.value.current_revision_id===body?.revision_id?sectionAudio.value.effective_rendition_id:null;
 usePreparedSection(player,bookId,id,prepareId,body?.revision_id);
 const feedback=<>{notice&&<Banner>{notice}</Banner>}{error&&<Banner kind="warn">{error}{pending&&<Button disabled={busy} onClick={()=>void readPending()}>重新读取</Button>}</Banner>}</>;
 const footer=(status:ReactNode,sub:string,buttons:ReactNode)=><><span className="workspace-message"><Icon name={editing?'edit':'history'}/><span><strong>{status}</strong><span>{sub}</span></span></span><div className="workspace-buttons">{buttons}</div></>;
 return <>
 {headerActions && createPortal(snapshot ? (
   <ActionMenu label="本节操作">
     <Button disabled={old} title={old ? '请先返回当前版本' : undefined} onClick={begin}>编辑正文</Button>
     <Button onClick={openHistory}>历史版本</Button>
     <a href={`/books/${bookId}/chapters/${chapterId}?action=rename&section=${id}`}>改名</a>
     <a href={`/books/${bookId}/chapters/${chapterId}?action=move&section=${id}`}>移动到…</a>
     <a href={`/books/${bookId}/chapters/${chapterId}?action=delete&section=${id}`}>删除这一节</a>
   </ActionMenu>
 ) : <Button variant="icon" aria-label="本节操作" disabled><Icon name="more" /></Button>, headerActions)}
 {snapshot && section && body && directory && currentChapter ?
   <main data-reader-selector={snapshotSelector.current??""} data-reader-path={url} data-reader-revision={body.revision_id} data-reader-current={!old} className="section-main" id="main" tabIndex={-1}>{feedback}{!bookmarks.editor&&!bookmarkSheet&&!(sectionAudio.sideVisible&&sideTab==="bookmarks")&&<BookmarkFeedback bookmarks={bookmarks}/>}<h1>{section.title}</h1><div className="p0-meta"><span>{body.char_count.toLocaleString()} 字</span><span>第 {body.number} 版正文</span><span>{bookmarks.items.length} 个书签</span>{sectionAudio.value?.effective_rendition_id&&<span>有声 {duration(sectionAudio.value.items.find(r=>r.id===sectionAudio.value?.effective_rendition_id)?.duration_ms??null)}</span>}</div>{!old&&sectionAudio.main}<BookmarkBanner snapshot={snapshot}/>{old&&new URLSearchParams(location.search).get('bookmark')!=='1'&&<Banner id="historical-revision"><span>正在查看第 {body.number} 版（当前为第 {section.current_revision.number} 版）</span><a href={url}>在当前版本中打开</a><Button disabled={busy} onClick={()=>void compare()}>与当前版本对比</Button><Button disabled={busy||!!pending} onClick={()=>setRestore(true)}>恢复为此版本</Button></Banner>}<ReadAlong routeReady={routeReady} bookmarkBusy={bookmarks.busy} bookmarks={bookmarks.items} key={id+body.revision_id} api={api} snapshot={snapshot} enabled={follow} audio={sectionAudio.value} audioError={!!sectionAudio.readError} activeParagraph={activeParagraph} setActiveParagraph={setActiveParagraph} suspended={!!mode}/><nav className="p0-pager" aria-label="上一节与下一节">{section.prev?<a href={sectionUrl(bookId,section.prev.chapter_id,section.prev.section_id)}><small>上一节</small>{section.prev.title}</a>:<span/>}{section.next&&<a href={sectionUrl(bookId,section.next.chapter_id,section.next.section_id)}><small>下一节</small>{section.next.title}</a>}</nav></main>
   : <main id="main" className="section-loading" tabIndex={-1}>
       {missing ? <NotFound /> : error ? <>
         <Banner kind="warn">{error}</Banner>
         <Button onClick={retryReader}>重新读取</Button>
         <a href="/library">返回我的书库</a>
       </> : <>
         {pendingTitle && <h1>{pendingTitle}</h1>}
         <p role="status" className="route-loading">正在读取…</p>
       </>}
     </main>}
 {editing&&editBase&&<Workspace title={mode==='edit'?'编辑正文':'预览差异'} book={editBase.directory.title} backLabel={mode==='edit'?'回到阅读':'返回修改'} onBack={()=>mode==='edit-diff'?setMode('edit'):requestClose()} status="草稿" footer={footer(mode==='edit'?'草稿未提交':'还没有提交',mode==='edit'?'只在这个标签页里，关掉前记得提交。':`提交后生成第 ${editBase.body.number+1} 版正文`,<><Button disabled={busy} onClick={()=>mode==='edit-diff'?setMode('edit'):requestClose()}>{mode==='edit-diff'?'返回修改':'放弃'}</Button><Button variant="primary" disabled={busy||!!pending||!snapshot} title={pending?'请先核对保存结果':!snapshot?'请先重新读取正文':undefined} onClick={()=>mode==='edit'?setMode('edit-diff'):void save()}>{busy?'正在保存…':mode==='edit'?'预览差异':'提交正文'}</Button></>)}>{feedback}{!snapshot&&!pending&&<Button disabled={busy} onClick={()=>void load()}>重新读取</Button>}{mode==='edit'?<div className="workspace-editor"><div className="workspace-edit-main"><div className="workspace-edit-head"><div><h2>{editBase.section.title}</h2></div><small>{Array.from(draft).length.toLocaleString()} 字 · 第 {editBase.body.number} 版的修改</small></div><div className="workspace-edit-body"><label className="sr" htmlFor="section-text">{editBase.section.title}的正文</label><textarea data-initial-focus id="section-text" autoFocus spellCheck={false} value={draft} disabled={busy} onChange={e=>{setDraft(e.target.value);draftRef.current=e.target.value;navigationState.current.dirty=e.target.value!==editBase.body.text;}}/></div></div><Consequences title={editBase.section.title} number={editBase.body.number} editing/></div>:<DiffBody number={editBase.body.number} chapter={editBase.section.chapter_title} position={editBase.section.position} title={editBase.section.title} before={editBase.body.text} after={draft}/>}</Workspace>}
 {(mode==='history'||mode==='history-diff')&&<Workspace title={mode==='history'?'这一节的历史':'预览差异'} book={directory?.title??''} backLabel={mode==='history-diff'?'返回历史':historyDetail?'返回版本列表':'回到阅读'} onBack={()=>mode==='history-diff'?setMode('history'):historyDetail?setHistoryDetail(false):closeWorkspace()} footer={footer(body?<><span className="history-desktop">正在看第 {body.number} 版</span><span className="history-mobile">{historyDetail?'正在看':'已选'}第 {body.number} 版</span></>:'正在读取…','只读，不影响当前正文',mode==='history-diff'?<Button onClick={()=>setMode('history')}>返回历史</Button>:<><Button className="history-desktop" disabled={busy||!snapshot} onClick={()=>void compare()}>与当前版本对比</Button>{!historyDetail&&<Button className="history-mobile" variant="primary" disabled={!snapshot} onClick={()=>setHistoryDetail(true)}>看这一版</Button>}<Button className={historyDetail?'':'history-desktop'} variant="primary" disabled={busy||!snapshot||!old||!!pending} title={!old?'这是当前版本':undefined} onClick={()=>setRestore(true)}>恢复这一版</Button></>)}>{feedback}{mode==='history'?<HistoryBody title={section?.title??''} chapter={section?.chapter_title??''} position={section?.position??0} versions={versions} selected={body?.revision_id??revision??''} body={body??null} current={section?.current_revision.id??''} detail={historyDetail} onSelect={selectVersion} error={historyError&&<Banner kind="warn">{historyError}<Button onClick={()=>void history()}>重新读取</Button></Banner>} loading={historyBusy} more={!!cursor} onMore={()=>void history(true)}/>:comparison&&<DiffBody readOnly number={section?.current_revision.number??0} chapter={section?.chapter_title??''} position={section?.position??0} title={section?.title??''} before={comparison.before} after={comparison.after}/>}</Workspace>}
 <ConfirmDialog open={discard} busy={busy} onClose={()=>{setDiscard(false);leaving.current?.cancel();leaving.current=null;}} onConfirm={()=>{setDiscard(false);clearDraft();closeWorkspace();const transaction=leaving.current;leaving.current=null;transaction?.proceed();}} title="放弃这一节的修改？" danger={false} label="放弃修改"><p>{pending?'本次写入结果尚未确认。离开不会撤销可能已经完成的写入，当前草稿会丢失。':'尚未保存的正文会丢失。'}</p>{pending&&<p>可以先核对这次写入的结果。<Button disabled={busy} onClick={()=>void readPending()}>重新读取</Button></p>}</ConfirmDialog>
 <ConfirmDialog className="section-restore" open={restore&&!!snapshot} onClose={()=>setRestore(false)} onConfirm={()=>void restoreVersion()} busy={busy} confirmDisabled={!!pending} disabledReason="请先核对恢复结果" title={`用第 ${body?.number} 版的内容写成第 ${(section?.current_revision.number??0)+1} 版`} danger={false} label={`写成第 ${(section?.current_revision.number??0)+1} 版`}><p>第 1 至第 {section?.current_revision.number} 版都留在历史里，不会被覆盖。</p><ul className="restore-changes"><li><Icon name="book"/><div>只替换「{section?.title}」<small>{section?.current_revision.char_count.toLocaleString()} 字变为 {body?.char_count.toLocaleString()} 字，其余 {(directory?.chapters.reduce((n,c)=>n+c.sections.length,0)??1)-1} 节不变</small></div></li></ul>{pending&&<Banner kind="warn">{error}<Button disabled={busy} onClick={()=>void readPending()}>重新读取</Button></Banner>}</ConfirmDialog>
 <Sheet closable={false} open={!!conflict} onClose={dismissConflict} closeDisabled={busy} title="这一节已在别处保存了新版本" subtitle={conflict?`${conflict.section.title}　现在是第 ${conflict.section.current_revision.number} 版`:''} subtitleKind="book"><p className="section-conflict">你的修改还在编辑框里，没有丢失。</p>{conflict&&<div className="section-conflict-actions"><Button variant="primary" disabled={busy||!!pending} onClick={()=>{setEditBase(conflict);void save(conflict);}}>以第 {conflict.section.current_revision.number} 版为基础，用我的内容保存</Button><Button disabled={busy} onClick={()=>{apply(conflict);clearDraft();closeWorkspace();}}>放弃我的修改，查看第 {conflict.section.current_revision.number} 版</Button></div>}</Sheet></>;
}
