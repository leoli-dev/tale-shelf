import {useEffect,useMemo,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import {Button} from '../../ui/Button';
import {readingList,positionUrl,type Progress} from './data';
import {message,type Api,type Book} from '../library/data';
export function ContinueReading({api,bookId,book}:{api:Api;bookId:string;book?:Book}){
 const scope=useMemo(()=>({api,bookId}),[api,bookId]),readScope=useMemo(()=>({scope,book}),[scope,book]);
 const latestScope=useRef(readScope);latestScope.current=readScope;
 const [resolved,setResolved]=useState<{scope:typeof scope;items:Progress[];error:string;loading:boolean}|null>(null),[retry,setRetry]=useState(0);
 const state=resolved?.scope===scope?resolved:null;
 // Reconcile during render too: a held progress response must never revive a removed target.
 const items=(state?.items??[]).filter(p=>!book||book.id===p.book_id&&book.chapters.some(c=>c.id===p.chapter_id&&c.sections.some(s=>s.id===p.section_id)));
 useEffect(()=>{
  let current=true;const valid=()=>current&&latestScope.current===readScope;
  setResolved(previous=>({scope,items:previous?.scope===scope?previous.items:[],error:'',loading:true}));
  void(async()=>{
   try{const page={items:[await api.request('/books/{book_id}/reading-progress',{pathParams:{book_id:bookId}})],next_cursor:null};
    const items=readingList<Progress>(page).items;if(valid())setResolved({scope,items,error:'',loading:false});
   }catch(e){if(valid())setResolved({scope,items:[],error:e instanceof ApiError&&e.status===404&&bookId?'':message(e),loading:false});}
  })();
  return()=>{current=false;};
 },[readScope,retry]);
 return state?.error?<p role="alert">{state.error}<Button onClick={()=>setRetry(n=>n+1)}>重新读取</Button></p>:items.length?<section className="continue-reading" aria-label="继续阅读">{items.map(p=><p key={p.book_id}>上次读到：{p.chapter_title} › {p.section_title}　<a className="ts-button" href={positionUrl(p)}>继续阅读</a></p>)}</section>:!state||state.loading?<p role="status">正在读取阅读位置…</p>:null;
}
