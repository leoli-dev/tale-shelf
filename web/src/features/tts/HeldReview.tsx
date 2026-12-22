import {useEffect,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import type {Api} from '../library/data';
import type {Job} from '../queue/data';
import {ConfirmBatch} from './ReviewConfirmation';
import {readReviews,finishOption,listenBatch,submitReview,type Batch} from './review-data';
import './HeldReview.css';

const href=(id:string)=>'/reviews?job='+encodeURIComponent(id);
type Counts=NonNullable<NonNullable<Job['automatic']>['review_counts']>;
export type ListenPreview=Counts & {model:string;skipListening?:boolean};

export function HeldReviewLinks({job,counts,listen,report}:{job:Job;counts:Counts;listen:(skip:boolean)=>void;report:()=>void}){
  const name=[job.section_title,job.model_display_name].filter(Boolean).join(' · ');
  return <span className="held-review">
    <span className="held-model">{job.model_display_name}</span>
    {counts.finish&&<Button className="held-finish p0-small" onClick={()=>listen(true)} aria-haspopup="dialog"
      aria-label={name+' · 自动完成剩余 '+Math.min(512,counts.pending)+' 段'} title="保留已选录音，每次处理最多 512 段剩余疑点，不调用 Astra。">
      <Icon name="check"/>自动完成剩余（{counts.pending>512?'前 512':counts.pending}）
    </Button>}
    {counts.astra>0&&<Button className="held-astra p0-small" onClick={()=>listen(false)} aria-haspopup="dialog"
      aria-label={name+' · Astra 自动选择 '+Math.min(128,counts.astra)+' 段'} title="听审费用非常高，确认后才会发送。">
      <Icon name="headphones"/>Astra 自动选择（{counts.astra>128?'前 128':counts.astra}）
    </Button>}
    <a className="held-manual" href={href(job.id)} aria-label={name+' · 待复核 '+counts.pending+' 段'}>
      待复核 {counts.pending} 段
    </a>
    <Button className="held-report p0-small" onClick={report} aria-haspopup="dialog"
      aria-label={name+' · 查看质检报告'}>报告</Button>
  </span>;
}

type Props={id:string;preview:ListenPreview;api:Api;close:()=>void;refresh:()=>void};

export function HeldListening({id,preview,api,close,refresh}:Props){
  const [action,setAction]=useState<Batch>();
  const [busy,setBusy]=useState(false),[error,setError]=useState('');
  const request=useRef<AbortController|null>(null);
  const {astra,pending,model,finish,skipListening}=preview;
  useEffect(()=>{
    const ctrl=new AbortController();
    request.current=ctrl;
    async function load(){
      const group:Batch['items']=[],items:Batch['items']=[];
      const seen=new Set<number>();
      let eligible=0,cursor:number|undefined;
      for(;;){
        const page=await readReviews(api,id,ctrl.signal,cursor);
        if(ctrl.signal.aborted)return;
        for(const p of page.items){
          if(seen.has(p.part)||seen.size>=pending||group.length&&group[0].model!==p.model)throw Error();
          seen.add(p.part);
          if(group.length<512)group.push(p);
          if(p.listen_version!=null){
            if(items.length&&items[0].listen_version!==p.listen_version)throw Error();
            eligible++;
            if(items.length<128)items.push(p);
          }
        }
        if(!page.next)break;
        cursor=page.next;
      }
      if(!group.length||eligible!==astra||seen.size!==pending||
        (finish&&!finishOption(group))||(!items.length&&!finish)){
        setError('候选或听审权限已变化，请关闭后重新查看本节。');
        return;
      }
      setAction(astra&&!skipListening?listenBatch(finish&&pending<=128?group:items):{kind:'finish',items:group});
    }
    void load().catch(()=>{
      if(!ctrl.signal.aborted)setError('无法读取最新候选，请关闭后重试。');
    });
    return ()=>{ctrl.abort();request.current=null;};
  },[api,id,astra,pending,finish,skipListening]);

  async function commit(batch:Batch){
    const ctrl=request.current;
    if(!ctrl||!action||error)return;
    // Consume the preview once, including when the response is lost.
    request.current=null;
    setBusy(true);
    try{
      await submitReview(api,id,batch,ctrl.signal);
    }catch(e){
      if(ctrl.signal.aborted)return;
      setBusy(false);
      setError(e instanceof ApiError&&(e.status===404||e.status===412)?
        '候选或听审权限已变化，请重新查看本节。':'无法确认提交结果。请在队列核对进度，系统不会自动重发。');
      return;
    }
    if(!ctrl.signal.aborted){refresh();close();}
  }
  return <ConfirmBatch action={action} model={model} error={error} busy={busy}
    fallbackFocus={()=>document.querySelector<HTMLElement>('[data-job-id="'+CSS.escape(id)+'"] .quality-link')}
    reviewHref={href(id)} cancel={()=>{if(!busy){if(error)refresh();close();}}} commit={batch=>void commit(batch)}/>;
}
