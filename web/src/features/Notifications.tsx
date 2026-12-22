import {useLayoutEffect,useRef,useState} from 'react';
import type {components} from '../api/schema';
import type {Api} from './library/data';
import {Sheet} from '../ui/Sheet';
import {Button} from '../ui/Button';
import {Icon} from '../ui/Icon';
import {removalReasons} from './removalReasons';
import './Notifications.css';

type Page=components['schemas']['Notifications'];
export function Notifications({api}:{api:Api}){
 const [open,setOpen]=useState(false),[page,setPage]=useState<Page|null>(null);
 const [error,setError]=useState(false),[pending,setPending]=useState(false);
 const sequence=useRef(0);
 async function load(cursor?:string,mark?:string){
  const n=++sequence.current;
  setPending(true);setError(false);
  try{
   if(mark)await api.request('/me/notifications/{id}/read',{method:'POST',pathParams:{id:mark}});
   if(n!==sequence.current)return;
   const v=await api.request('/me/notifications',{query:cursor?{cursor}:{limit:open?'20':'1'}}) as Page;
   if(n!==sequence.current)return;
   if(!Array.isArray(v.items)||!Number.isSafeInteger(v.unread_count)||v.items.some(i=>!Object.hasOwn(removalReasons,i.reason)))throw Error();
   setPage(prev=>cursor&&prev?{...v,items:[...prev.items,...v.items]}:v);
  }catch{
   if(n===sequence.current){setPage(null);setError(true);}
  }finally{if(n===sequence.current)setPending(false);}
 }
 useLayoutEffect(()=>{
  setPage(null);void load();
  const timer=open?undefined:setInterval(()=>void load(),60000);
  return()=>{sequence.current++;clearInterval(timer);};
 },[api,open]);
 const count=page?.unread_count??0;
 return <>
  <Button variant="icon" className="inbox-trigger" aria-label={count?'站内通知，未读 '+count+' 条':'站内通知'} title="站内通知" aria-haspopup="dialog" onClick={()=>setOpen(true)}>
   <Icon name="bell"/>{count>0&&<b>{count>99?'99+':count}</b>}
  </Button>
  {open&&<Sheet open title="站内通知" onClose={()=>setOpen(false)}>
   <div className="inbox-items" aria-busy={pending}>
    {error&&<p role="alert">暂时无法更新通知。<Button onClick={()=>void load()}>重新读取</Button></p>}
    {pending&&<p role="status">正在更新…</p>}
    {page&&!page.items.length&&<p>暂无通知</p>}
    {page?.items.map(i=><article key={i.id}>
     <small>{!i.read&&<strong>未读 · </strong>}{new Date(i.created_at_ms).toLocaleString('zh-CN')}</small>
     <p>管理员已移除《<bdi>{i.book_title}</bdi>》<bdi>{i.chapter_title}</bdi> / <bdi>{i.section_title}</bdi> 的音频版本（<bdi>{i.voice_display_name}</bdi>，生成于 {new Date(i.generated_at_ms).toLocaleString('zh-CN')}），原因是{removalReasons[i.reason]}。正文已保留。</p>
     {i.book_id&&i.chapter_id&&i.section_id&&<a onClick={()=>setOpen(false)} href={`/books/${encodeURIComponent(i.book_id)}/chapters/${encodeURIComponent(i.chapter_id)}/sections/${encodeURIComponent(i.section_id)}`}>前往章节选择其他版本或重新生成</a>}
     {!i.read&&<Button disabled={pending} onClick={()=>void load(undefined,i.id)}>标为已读</Button>}
    </article>)}
    {page?.next_cursor&&<Button disabled={pending} onClick={()=>void load(page.next_cursor!)}>更多通知</Button>}
   </div>
  </Sheet>}
 </>;
}
