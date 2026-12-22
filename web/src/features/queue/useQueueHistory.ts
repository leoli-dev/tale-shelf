import {useEffect,useRef,useState} from 'react';
import type {Api} from '../library/data';
import {message} from '../library/data';
import {historyPage,queueFilters,compareHistoryVersion,type FilterData,type Job} from './data';
import {historyRetainsBeyond30Days} from '../tts/factory.ts';
type Page=ReturnType<typeof historyPage>&{clockOffset:number};
type State={scope:string;items:Job[];next_cursor:string|null;version:string;extent:number;serverOffset:number;loading:boolean;error:string};
const empty=(scope:string):State=>({scope,items:[],next_cursor:null,version:'0:0',extent:20,serverOffset:0,loading:true,error:''});
export function useQueueHistory({api,actor,tab,book,chapter,facet,admitFacet,beginFacetRead}:{api:Api;actor:string;tab:string;book:string;chapter:string;facet:FilterData|null;admitFacet:(data:FilterData,ticket:{serial:number;key:string})=>void;beginFacetRead:()=>{serial:number;key:string}}){
 const scope=actor+'|'+tab+'|'+book+'|'+chapter,status=tab==='failed'?'failed':'completed';
 const [state,setState]=useState<State>(()=>empty(scope));const latest=useRef(state);latest.current=state;
 const owner=useRef(scope);owner.current=scope;const epoch=useRef(0),controller=useRef<AbortController|null>(null),desired=useRef(20),inFlightVersion=useRef<string|null>(null);
 const known=useRef({actor,version:'0:0'});if(known.current.actor!==actor)known.current={actor,version:'0:0'};
 if(facet&&compareHistoryVersion(facet.history_version,known.current.version)>0)known.current.version=facet.history_version;
 const query:Record<string,string>={...(book?{book_id:book}:{}),...(chapter?{chapter_id:chapter}:{})};
 async function readPage(signal:AbortSignal,cursor:string|null,limit:number):Promise<Page>{const page=historyPage(await api.request('/jobs/history',{query:{...query,status,limit:String(limit),...(cursor?{cursor}:{})},signal}));return {...page,clockOffset:page.server_now_ms-Date.now()};}

 async function validate(signal:AbortSignal){if(signal.aborted||owner.current!==scope)throw new Error('读取已取消');const ticket=beginFacetRead();const data=queueFilters(await api.request('/jobs/filters',{query,signal}));if(!signal.aborted&&owner.current===scope){if(compareHistoryVersion(data.history_version,known.current.version)>0)known.current.version=data.history_version;inFlightVersion.current=known.current.version;admitFacet(data,ticket);}return data.history_version;}
 async function load(more=false,rebase=false){
  if(tab==='active'||owner.current!==scope)return;
  const previous=latest.current.scope===scope?latest.current:empty(scope);
  const target=more?Math.max(desired.current,previous.extent)+20:rebase?desired.current:20;desired.current=target;
  controller.current?.abort();const request=new AbortController();controller.current=request;const serial=++epoch.current;inFlightVersion.current=previous.version;
  const owns=()=>!request.signal.aborted&&owner.current===scope&&serial===epoch.current;
  setState(s=>({...(s.scope===scope?s:empty(scope)),loading:true,error:''}));
  try{
   let result:{items:Job[];next_cursor:string|null;version:string;serverOffset:number}|null=null;
   if(more&&previous.next_cursor){const page=await readPage(request.signal,previous.next_cursor,20);if(!owns())return;inFlightVersion.current=page.history_version;const current=await validate(request.signal);if(page.history_version===previous.version&&current===page.history_version&&compareHistoryVersion(known.current.version,current)<=0)result={items:[...new Map([...previous.items,...page.items].map(j=>[j.id,j])).values()],next_cursor:page.next_cursor,version:page.history_version,serverOffset:page.clockOffset};}
   for(let attempt=0;!result&&attempt<3;attempt++){
    let cursor:string|null=null,items:Job[]=[],version:string|null=null,offset=0,consistent=true;
    do {const page=await readPage(request.signal,cursor,Math.min(100,target-items.length));if(!owns())return;if(version!==null&&page.history_version!==version){consistent=false;break;}version=page.history_version;inFlightVersion.current=version;items.push(...page.items);cursor=page.next_cursor;offset=page.clockOffset;}while(cursor&&items.length<target);
    if(!consistent)continue;const current=await validate(request.signal);if(version===current&&compareHistoryVersion(known.current.version,current)<=0)result={items,next_cursor:cursor,version:version!,serverOffset:offset};
   }
   if(!result)throw new Error('任务记录正在更新，请重新读取。');
   if(!request.signal.aborted&&owner.current===scope&&serial===epoch.current&&compareHistoryVersion(result.version,known.current.version)>=0){setState({scope,...result,extent:target,loading:false,error:''});}
  }catch(error){if(!request.signal.aborted&&owner.current===scope&&serial===epoch.current)setState(s=>({...(s.scope===scope?s:empty(scope)),loading:false,error:message(error)}));}
  finally{if(owner.current===scope&&serial===epoch.current)inFlightVersion.current=null;}
 }
 useEffect(()=>{desired.current=20;setState(empty(scope));if(tab!=='active')void load();return()=>{epoch.current++;controller.current?.abort();inFlightVersion.current=null;};},[api,scope]);
 useEffect(()=>{if(tab==='active'||owner.current!==scope)return;const current=latest.current;if(current.scope!==scope||current.loading&&current.items.length===0)return;const version=facet?.history_version;if(version&&compareHistoryVersion(version,current.version)>0&&(!inFlightVersion.current||compareHistoryVersion(inFlightVersion.current,version)<0))void load(false,true);},[facet?.history_version,scope]);
 const current=state.scope===scope?state:empty(scope);
 // A server-calibrated timer removes each newly expired row and rearms from the
 // remaining admitted rows even if queue/facet requests are offline or held.
 useEffect(()=>{if(tab==='active'||!current.items.length)return;const expiring=current.items.filter(j=>!historyRetainsBeyond30Days(j));if(!expiring.length)return;const now=Date.now()+current.serverOffset;const next=Math.min(...expiring.map(j=>j.finished_at_ms??0))+30*86400000+1;const timer=setTimeout(()=>{if(owner.current!==scope)return;setState(s=>s.scope!==scope?s:{...s,items:s.items.filter(j=>historyRetainsBeyond30Days(j)||(j.finished_at_ms??0)>=Date.now()+s.serverOffset-30*86400000)});void load(false,true);},Math.max(1,Math.min(2147483647,next-now)));return()=>clearTimeout(timer);},[state,scope]);
 const stale=compareHistoryVersion(known.current.version,current.version)>0;
 // Preserve the requested page size across a failed append and its retry.
 const extending=!!current.next_cursor&&desired.current>current.extent;
 return {...current,stale,extending,more:()=>load(true),refresh:()=>load(false,true)};
}
