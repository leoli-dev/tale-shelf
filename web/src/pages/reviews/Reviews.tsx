import {useEffect,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import type {components} from '../../api/schema';
import type {RouteProps} from '../../routes';
import {json} from '../../features/library/data';
import {Banner} from '../../ui/Banner';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import '../../ui/Form.css';
import './Reviews.css';

import {inGroup,partKey,reviewPage,readReviews,selections,submitReview,type Batch,type Page,type Part,type Decision,type Filter} from '../../features/tts/review-data';
import {ConfirmBatch} from '../../features/tts/ReviewConfirmation';
import {ReviewCard} from './ReviewCard';
import {ReviewBatch} from './ReviewBatch';
export {reviewPage};

type Watch={id:string;action:'regenerate'|'listen'|'finish'};
type Job=components['schemas']['Job'];
const active=(j:Job)=>['queued','running','retry_wait'].includes(j.status);

export function Reviews({api}:RouteProps){
  const job=new URLSearchParams(location.search).get('job')??'';
  const [page,setPage]=useState<Page>(),[error,setError]=useState(''),[notice,setNotice]=useState('');
  const [busy,setBusy]=useState(false),[watch,setWatch]=useState<Watch>();
  const [filter,setFilter]=useState<Filter>('all'),[selected,select]=useState<number[]>([]);
  const [batch,prompt]=useState<Batch>();
  function changeFilter(key:Filter){setFilter(key);select([]);prompt(undefined);}
  const op=useRef<AbortController|null>(null);
  async function run(work:(signal:AbortSignal)=>Promise<void>){
    if(op.current)return;
    const ctrl=new AbortController();op.current=ctrl;
    setBusy(true);setError('');
    try{await work(ctrl.signal);}
    catch(e){
      if(ctrl.signal.aborted)return;
      if(e instanceof ApiError&&(e.status===401||e.status===403||e.kind==='stale-session')){setPage(undefined);setWatch(undefined);}
      changeFilter('all');
      const changed=e instanceof ApiError&&(e.status===404||e.status===412);
      if(changed)setPage(undefined);
      setError(changed?'候选或授权已变化，请刷新列表后再操作。':
        e instanceof ApiError?e.detail||e.message:'无法核对结果，请刷新列表。');
    }finally{if(!ctrl.signal.aborted){op.current=null;setBusy(false);}}
  }
  async function read(signal:AbortSignal,after?:number,resume=false){
    changeFilter('all');
    const {items,next}=await readReviews(api,job,signal,after);
    if(signal.aborted)return;
    if(job&&resume&&!items.length){
      const j=await api.request('/jobs/{id}',{signal,pathParams:{id:job}}) as Job;
      if(signal.aborted)return;
      if(active(j)&&j.automatic&&j.chunks_total===j.automatic.checked){
        const action=j.automatic.phase==='synthesis'?'regenerate':j.automatic.phase==='finishing'?'finish':'listen';
        setWatch({id:job,action});setNotice('本节正在处理，完成后自动刷新。');
      }else if(j.status!=='completed')setNotice('本节目前无法复核，请查看队列中的任务状态。');
      else setNotice('本节已完成。');
    }
    setPage(old=>({items:after&&old&&!job?[...old.items,...items]:items,next}));
  }
  useEffect(()=>{
    setPage(undefined);setNotice('');setWatch(undefined);void run(s=>read(s,undefined,true));
    return ()=>{op.current?.abort();op.current=null;};
  },[api,job]);
  useEffect(()=>{
    if(!watch)return;
    let timer:ReturnType<typeof setTimeout>;
    const ctrl=new AbortController();
    async function poll(){
      try{
        const item=await api.request('/jobs/{id}',{signal:ctrl.signal,pathParams:{id:watch!.id}}) as Job;
        if(ctrl.signal.aborted)return;
        if(active(item)){
          const s=item.automatic;
          if(s?.phase==='finishing')setNotice('正在自动完成'+(s.current_part?'第 '+s.current_part+' 段':'剩余段落')+'，完成后自动刷新。');
          else if(watch?.action==='listen'&&s?.current_part)setNotice('Astra 正在听审第 '+s.current_part+' 段，完成后自动刷新。');
          timer=setTimeout(poll,3000);return;
        }
        if(op.current){timer=setTimeout(poll,1000);return;}
        setWatch(undefined);
        const pending=item.status==='paused'&&item.automatic?.phase==='review';
        setNotice(item.status==='completed'?'复核与拼接完成。':pending?
          watch?.action==='regenerate'?'重读已结束，请试听可用候选。':'本轮处理结束，以下段落仍待复核。':'请到生成队列查看任务状态。');
        void run(s=>read(s));
      }catch{if(!ctrl.signal.aborted){setWatch(undefined);setNotice('');setError('暂时无法核对进度，请刷新列表。');}}
    }
    timer=setTimeout(poll,1800);
    return ()=>{ctrl.abort();clearTimeout(timer);};
  },[watch,api]);
  function decide(p:Part,body:Decision){
    void run(async signal=>{
      const result=await api.request('/narration-reviews/{id}/{part}',{signal,method:'POST',
        pathParams:{id:p.job_id,part:String(p.part)},...json(body)}) as {status:string};
      if(signal.aborted)return;
      if(body.action==='regenerate'&&result?.status!=='queued')throw Error('invalid regeneration');
      if(!['paused','queued'].includes(result?.status))throw Error('invalid decision');
      select([]);
      if(body.action==='regenerate'){setNotice('正在重读这一段，完成后将自动刷新。');setWatch({id:p.job_id,action:'regenerate'});}
      else setNotice(result.status==='queued'?'本节复核完毕，已排队拼接。':'已采用第 '+p.part+' 段，其他片段仍待复核。');
      setPage(old=>old&&({...old,items:old.items.filter(row=>body.action==='regenerate'?row.job_id!==p.job_id:partKey(row)!==partKey(p))}));
    });
  }
  function processBatch(batch:Batch){
    const {kind,items}=batch;
    if(!job||!items.length||items.length>(kind==='finish'?512:128)||items.some(p=>p.job_id!==job))return;
    prompt(undefined);
    void run(async signal=>{
      if(kind!=='originals'){
        await submitReview(api,job,batch,signal);
        if(signal.aborted)return;
        changeFilter('all');setPage({items:[],next:null});
        setWatch({id:job,action:kind});
        setNotice((kind==='finish'?'已提交 '+items.length+' 段自动完成':'已提交 '+items.filter(p=>p.listen_version!=null).length+' 段给 Astra 听审')+'，完成后自动刷新。');
      }else{
        const result=await api.request('/narration-reviews/{id}/originals',{
          signal,method:'POST',pathParams:{id:job},...json({selections:selections(items),confirm_originals:true})
        }) as {status:string};
        if(signal.aborted)return;
        if(!['queued','paused'].includes(result?.status))throw Error('invalid result');
        const parts=new Set(items.map(p=>p.part));
        setPage(old=>old&&({...old,items:old.items.filter(row=>!parts.has(row.part))}));
        changeFilter('all');
        setNotice('已采用 '+items.length+' 段原版。'+(result.status==='queued'?'本节复核完毕，已排队拼接。':'其他片段仍待复核。'));
      }
    });
  }
  const rows=page?.items??[],first=rows[0];
  const visible=rows.filter(p=>inGroup(p,filter));
  return <section className="review-page" aria-busy={busy}>
    <div className="review-intro">
      <div>
        {job&&first&&<><p>{first.book}　/　{first.chapter}</p><h2>{first.section} · {(page?.next||rows[0].part>1)?'本页 ':''}{rows.length} 段待复核</h2></>}
        {!job&&<p>点「只看本节」筛选疑点、批量采用或使用管理员启用的 Astra 听审。</p>}
      </div>
      {!watch&&<Button aria-label="刷新列表" disabled={busy} onClick={()=>{setNotice('');void run(s=>read(s,undefined,true));}}><Icon name="refresh"/><span>刷新列表</span></Button>}
      <p>可直接采用，也可先试听或重读。全部选定后自动拼接。{job&&<> <a href="/reviews">全部待复核</a></>}</p>
    </div>
    {error&&<Banner kind="warn">{error}</Banner>}
    {notice&&<p role="status">{notice} <a href="/queue">查看队列</a></p>}
    {!page&&!error&&<p role="status">正在读取待复核片段…</p>}
    {job&&first&&<ReviewBatch items={rows} visible={visible} selected={selected} filter={filter}
      changeFilter={changeFilter} select={select} busy={busy} prompt={prompt}/>}
    {visible.map(p=><ReviewCard key={partKey(p)+'/'+p.takes[0].digest} part={p} scoped={!!job} selected={selected.includes(p.part)}
      toggle={()=>select(old=>old.includes(p.part)?old.filter(n=>n!==p.part):[...old,p.part])}
      locked={busy||watch?.id===p.job_id} generating={!!watch} submit={decide}/>)}
    {first&&!visible.length&&<Button onClick={()=>changeFilter('all')}>当前筛选已处理完，查看其他疑点</Button>}
    {page?.next?<Button disabled={busy} onClick={()=>void run(s=>read(s,page.next!))}>{job?'下一批待复核':'加载更多'}</Button>:
      page&&!rows.length&&!watch&&!error&&<div className="p0-card review-empty"><Icon name="check"/> 目前没有待复核的片段</div>}
    {batch&&<ConfirmBatch action={batch} cancel={()=>prompt(undefined)} commit={processBatch}/>}
  </section>;
}
