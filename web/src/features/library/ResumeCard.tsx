import {AudioDownload} from '../../ui/AudioDownload';
import {useEffect,useRef,useState,type ReactNode,type MouseEvent} from 'react';
import {resumeView,readingResumeUrl,type Resume} from './resume-data';
import {ApiError} from '../../api/client';
import {Button} from '../../ui/Button';
import {ResumeCardContent} from './ResumeCardContent';
import {usePlayer,usePlayerState} from '../player/PlayerProvider';
import {message,navigate,type Api} from './data';
import './ResumeCard.css';
import {Icon} from '../../ui/Icon';
import {sectionUrl,book as parseBook,type Book} from './data';
import type {BookEntry} from '../player/player-engine';
export function ResumeCard({api,book,readDirectory,fallback}:{api:Api;fallback?:ReactNode;book?:Book;readDirectory?:(current:()=>boolean)=>Promise<Book>}){
 const player=usePlayer(),state=usePlayerState(),[result,setResult]=useState<{api:Api;value:Resume|null}|null>(null),[error,setError]=useState(''),[retry,setRetry]=useState(0),[notice,setNotice]=useState(''),[readingBusy,setReadingBusy]=useState(false),[attempt,setAttempt]=useState<{bookId:string;sectionId:string;renditionId:string;generation:number;startGeneration:number;handled:boolean;startFailed:boolean}|null>(null);
 const scope=useRef(api),activation=useRef(0),directoryReader=useRef(readDirectory),mismatch=useRef<{key:string;source:Book;missing:boolean}|null>(null),refreshedAttempt=useRef<{bookId:string;retry:number}|null>(null);scope.current=api;directoryReader.current=readDirectory;
 const [initial,setInitial]=useState<{book:Book;entry:BookEntry|null}|null>(null);
 useEffect(()=>{mismatch.current=null;refreshedAttempt.current=null;setResult(null);setInitial(null);setAttempt(null);setNotice('');setReadingBusy(false);return()=>{activation.current++;};},[api,book?.id]);
 useEffect(()=>{let current=true;setError('');void (async()=>{
  let directory=book;
  if(book&&retry>0&&(refreshedAttempt.current?.bookId!==book.id||refreshedAttempt.current.retry!==retry)){
   const fresh=await (directoryReader.current?.(()=>current)??api.request('/books/{id}',{pathParams:{id:book.id}}).then(parseBook));
   if(!current)return;if(fresh.id!==book.id)throw Error('目录读取失败，请重新读取。');
   refreshedAttempt.current={bookId:book.id,retry};
   directory=fresh;
  }
  let value=resumeView(await (book?api.request('/books/{book_id}/resume',{pathParams:{book_id:book.id}}):api.request('/me/resume')));
  if(!current)return;
  if(directory&&value&&(value.book_id!==directory.id||!directory.chapters.some(c=>c.sections.some(s=>s.id===value!.section_id)))){
   if(value.book_id!==directory.id)throw Error('继续位置读取失败，请重新读取。');
   const key=directory.id+':'+value.section_id;
   if(mismatch.current?.key!==key||!mismatch.current.missing&&mismatch.current.source!==directory){
    const source=directory;mismatch.current={key,source,missing:false};
    const fresh=await (directoryReader.current?.(()=>current)??api.request('/books/{id}',{pathParams:{id:directory.id}}).then(parseBook));
    if(!current)return;if(fresh.id!==directory.id)throw Error('目录读取失败，请重新读取。');
    mismatch.current={key,source,missing:!fresh.chapters.some(c=>c.sections.some(s=>s.id===value!.section_id))};directory=fresh;
   }
   if(!directory?.chapters.some(c=>c.sections.some(s=>s.id===value!.section_id)))value=null;
  }else mismatch.current=null;
  if(directory&&!value){const entry=await player.bookEntry(directory,undefined,()=>current);if(!current)return;setInitial({book:directory,entry});}
  setResult({api,value});
 })().catch(e=>{if(current)setError(message(e));});return()=>{current=false;};},[api,book,retry,player]);
 const candidate=result?.api===api?result.value:null;
 const r=candidate&&(!book||candidate.book_id===book.id&&book.chapters.some(c=>c.sections.some(s=>s.id===candidate.section_id)))?candidate:null;
 useEffect(()=>{
  if(!attempt||attempt.handled||!state.error||player.startGeneration!==attempt.startGeneration)return;
  if(attempt.startFailed){if(player.startingBook!==attempt.bookId)return;}
  else{
   if(player.mediaFailureGeneration!==attempt.generation||player.selectionGeneration!==attempt.generation)return;
   if(state.book?.id!==attempt.bookId||state.queue[state.index]?.id!==attempt.sectionId||state.rendition?.id!==attempt.renditionId)return;
  }
  attempt.handled=true;setRetry(n=>n+1);
 },[attempt,r,state,player]);
 async function activateReading(event:MouseEvent<HTMLAnchorElement>){
  if(event.defaultPrevented||event.button!==0||event.metaKey||event.ctrlKey||event.shiftKey||event.altKey||event.currentTarget.target&&event.currentTarget.target!=='_self')return;
  event.preventDefault();if(readingBusy||!r)return;const token=++activation.current;setReadingBusy(true);setNotice('');
  try{const url=await readingResumeUrl(api,r);if(scope.current===api&&activation.current===token)navigate(url);}
  catch(e){if(scope.current===api&&activation.current===token){setNotice(e instanceof ApiError&&e.status===404?'阅读位置已更新，请重新选择。':message(e));setRetry(n=>n+1);}}
  finally{if(scope.current===api&&activation.current===token)setReadingBusy(false);}
 }
 async function startListening(bookId:string,sectionId:string,renditionId:string,entry?:BookEntry){
  if(player.startingBook===bookId&&state.phase==='loading')return;
  const token=++activation.current;setAttempt(null);
  const pending=entry?player.startBookEntry(bookId,entry):player.start(bookId,sectionId,renditionId),startGeneration=player.startGeneration;await pending;
  if(scope.current!==api||activation.current!==token)return;
  if(player.startGeneration!==startGeneration){setRetry(n=>n+1);return;}
  setAttempt({bookId,sectionId,renditionId,startGeneration,generation:player.selectionGeneration,handled:false,startFailed:!!player.snapshot().error});
 }
 async function activateListening(){if(r?.listen)await startListening(r.book_id,r.section_id,r.listen.rendition_id);}

 if(error)return <p role="alert">{error}<Button onClick={()=>setRetry(n=>n+1)}>重新读取</Button></p>;
 const busy=!!(r||book)&&player.startingBook===(r?.book_id??book?.id)&&state.phase==='loading';
 if(book){
  const chapter=book.chapters.find(c=>c.sections.length);
  const first=chapter&&{chapter,section:chapter.sections[0]};
  const pending=initial?.book.id===book.id?initial.entry:null;
  const entrySection=pending&&book.chapters.find(c=>c.sections.some(s=>s.id===pending.sectionId))?.sections.find(s=>s.id===pending.sectionId);
  const entry=entrySection?pending:null;
  const action=r?.kind==='listen'?'继续收听':'继续阅读';
  const label=r?`${action} · ${r.section_title}`:entry?'开始收听':'开始阅读';
  const resumeLabel=r&&<span>{action}<span className="resume-section"> · {r.section_title}</span></span>;
  const minutes=r?Math.max(0,Math.floor((Date.now()-r.updated_at_ms)/60000)):0;
  const ago=minutes<1?'刚刚':minutes<60?`${minutes} 分钟前`:minutes<1440?`${Math.floor(minutes/60)} 小时前`:`${Math.floor(minutes/1440)} 天前`;
  return <>{r?.kind==='read'?<a className="ts-button ts-primary book-resume-action" aria-label={label} aria-busy={readingBusy} aria-disabled={readingBusy} onClick={e=>void activateReading(e)} href={sectionUrl(r.book_id,r.chapter_id,r.section_id)+`?revision=${encodeURIComponent(r.read!.revision_id)}&offset=${r.read!.char_offset}`}><Icon name="book"/>{resumeLabel}</a>:r?<Button className="book-resume-action" aria-label={label} variant="primary" aria-busy={busy} aria-disabled={busy} onClick={()=>void activateListening()}><Icon name="play"/>{resumeLabel}</Button>:entry?<Button className="book-resume-action" aria-label={label} variant="primary" aria-busy={busy} aria-disabled={busy} onClick={()=>{if(!busy)void startListening(book.id,entry.sectionId,entry.renditionId,entry);}} title={busy?'正在读取音频':undefined}><Icon name="play"/><span>{label}</span></Button>:first&&result&&initial?.book.id===book.id?<a className="ts-button ts-primary" href={sectionUrl(book.id,first.chapter.id,first.section.id)}><Icon name="book"/><span>{label}</span></a>:null}<p className="book-resume-explanation">{r?.listen?<AudioDownload id={r.listen.rendition_id} label={r.section_title}/>:!r&&entry?<AudioDownload id={entry.renditionId} label={entrySection?.title??book.title}/>:null}{r?`上次${r.kind==='listen'?'听到':'读到'} ${r.chapter_title} › ${r.section_title}${r.listen?.voice_display_name?' · '+r.listen.voice_display_name:''} · ${ago}`:entrySection?`从「${entrySection.title}」开始收听。`:first?'从第一节开始阅读。':'这本书还没有节。'}{notice&&<span role="status">{notice}</span>}</p></>;
 }
 if(result&&!r&&!notice)return fallback??null;
 return <ResumeCardContent r={r} busy={busy} readingBusy={readingBusy} notice={notice} onRead={event=>void activateReading(event)} onListen={()=>void activateListening()} onRetry={()=>setRetry(n=>n+1)}/>;
}
