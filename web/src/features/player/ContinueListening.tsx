import {useEffect,useMemo,useRef,useState} from 'react';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {ApiError} from '../../api/client';
import {book as parseBook,type Api,type Book} from '../library/data';
import {listeningView} from './playback-data';
import type {BookEntry} from './player-engine';
import {bookResumeLabel} from './entry-copy';
import {usePlayer,usePlayerState} from './PlayerProvider';
import './ContinueListening.css';
export function ContinueListening({api,bookId,book}:{api:Api;bookId:string;book?:Book}){
 const p=usePlayer(),s=usePlayerState(),scope=useMemo(()=>({api,bookId,p}),[api,bookId,p]);
 type Entry={label:string;chapterTitle?:string;sectionTitle?:string;target?:BookEntry};
 const [resolved,setResolved]=useState<{scope:typeof scope;entry:Entry|null;error:boolean}|null>(null),[retry,setRetry]=useState(0);
 const latestScope=useRef(scope);latestScope.current=scope;
 const entry=resolved?.scope===scope?resolved.entry:null,error=resolved?.scope===scope&&resolved.error;
 const busy=p.startingBook===bookId&&s.phase==='loading';
 useEffect(()=>{
  let current=true;const valid=()=>current&&latestScope.current===scope;
  // Keep the last resolved CTA during same-scope reads; never carry it across books/accounts.
  setResolved(previous=>({scope,entry:previous?.scope===scope?previous.entry:null,error:false}));
  void(async()=>{
   let next:Entry|null=null;
   if(book){
    const directory=parseBook(await api.request('/books/{id}',{pathParams:{id:bookId}}));if(!valid())return;
    const target=await p.bookEntry(directory,undefined,valid);
    if(target){const chapter=directory.chapters.find(c=>c.sections.some(s=>s.id===target.sectionId)),section=chapter?.sections.find(s=>s.id===target.sectionId);next={target,label:target.resume?bookResumeLabel(directory,target.sectionId)!:'开始收听',...(target.resume?{chapterTitle:chapter?.title,sectionTitle:section?.title}:{})};}
   }else{try{listeningView(await api.request('/books/{id}/listening',{pathParams:{id:bookId}}));next={label:'继续收听'};}catch(e){if(!(e instanceof ApiError&&e.status===404))throw e;}}
   if(valid())setResolved({scope,entry:next,error:false});
  })().catch(()=>{if(valid())setResolved(previous=>({scope,entry:previous?.scope===scope?previous.entry:null,error:true}));});
  return()=>{current=false;};
 },[scope,api,bookId,book,p,retry,s.rendition?.id,s.phase]);
 if(!entry&&!error)return null;
 const label=error?'重新读取收听位置':busy?'正在读取…':entry!.label;
 // Native disabled blurs a focused button in Thorium. Guard activation while keeping focus.
 return <Button className={`listening-entry${book?' book-listening-entry':''}`} aria-label={label} variant={book?'primary':undefined} aria-disabled={busy} aria-busy={busy} title={busy?'正在读取音频':undefined} onClick={()=>{if(busy)return;if(error)setRetry(n=>n+1);else if(entry)void(entry.target?p.startBookEntry(bookId,entry.target):p.start(bookId));}}><Icon name={book?'play':'headphones'}/>&nbsp;{error?<span>{label}</span>:book&&entry?.sectionTitle?<><span>从 </span><span className="listening-chapter-name">{entry.chapterTitle}</span><span> › </span><span className="listening-section-name">{entry.sectionTitle}</span><span> 继续</span></>:<span>{entry?.label}</span>}{busy&&<span className="listening-busy-label" aria-hidden="true"><Icon name={book?'play':'headphones'}/>&nbsp;正在读取…</span>}</Button>;
}
