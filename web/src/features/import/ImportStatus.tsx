import { useEffect,useState,useSyncExternalStore } from 'react';
import { Button } from '../../ui/Button';
import { Banner } from '../../ui/Banner';
import { Progress } from '../../ui/Progress';
import { uploadRunner } from './upload-runner';
import { object,string,summary,message,type Api,type ImportSummary } from './types';
import './ImportStatus.css';
export function ImportStatus({api,library=false}:{api:Api;library?:boolean}){
 const snapshot=useSyncExternalStore(uploadRunner.subscribe,uploadRunner.getSnapshot),[pending,setPending]=useState<ImportSummary[]>([]),[error,setError]=useState(''),[attempt,setAttempt]=useState(0);
 useEffect(()=>{if(!library)return;let alive=true;setError('');void (async()=>{const items:ImportSummary[]=[];let cursor:string|undefined;do{const r=object(await api.request('/imports',{query:{status:'uploading',limit:'100',...cursor?{cursor}:{}}}));if(!Array.isArray(r.items))throw new Error('导入列表无效。');items.push(...r.items.map(summary));cursor=r.next_cursor===null?undefined:string(r.next_cursor);}while(cursor&&alive);if(alive)setPending(items);})().catch(e=>{if(alive)setError(message(e));});return()=>{alive=false;};},[api,library,attempt]);
 const active=uploadRunner.current(api)?[...snapshot.imports.values()].filter(v=>v.status==='uploading'):[];
 const items=library?[...new Map([...pending,...active].filter(v=>v.status==='uploading'&&snapshot.imports.get(v.id)?.status!=='committed').map(v=>[v.id,v])).values()]:snapshot.active>0?active:[];
 const [titles,setTitles]=useState<Record<string,string>>({});const targets=items.map(i=>i.target_book_id).filter((id):id is string=>Boolean(id)).join(',');
 useEffect(()=>{let alive=true;for(const id of new Set(targets.split(',').filter(Boolean)))if(!titles[id])void api.request('/books/{id}',{pathParams:{id}}).then(v=>{const title=string(object(v).title);if(alive)setTitles(current=>({...current,[id]:title}));}).catch(()=>{});return()=>{alive=false;};},[api,targets]);
 return <div className="import-status">{library&&error&&<Banner kind="warn">{error}<Button onClick={()=>setAttempt(n=>n+1)}>重试</Button></Banner>}{items.map(v=>{const total=Object.values(v.counts).reduce((n,c)=>n+c,0);return <Banner key={v.id}><a href={`/import/${v.id}`}>{library?'有未完成的导入：':'导入中：'}《{v.book_title??titles[v.target_book_id??'']??'正在加载…'}》 {v.counts.ready}/{total}</a>{!library&&<Progress value={v.counts.ready/Math.max(1,total)*100} label="导入中"/>}</Banner>;})}</div>;
}
