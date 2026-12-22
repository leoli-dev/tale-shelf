import {useEffect,useState} from 'react';
import type {Api} from '../library/data';
import type {Job} from '../queue/data';
import {Button} from '../../ui/Button';
import {QualityLink} from './QualityReport';
import {ReviewAudio} from './ReviewAudio';
import {reportView} from './quality';

export function ReviewItem({api,job,busy,cancel}:{api:Api;job:Job;busy:boolean;cancel:()=>void}){
 const [digest,setDigest]=useState<string>();
 const [failed,setFailed]=useState(false);
 const [attempt,retry]=useState(0);
 const label=job.preset_name??job.voice_display_name;
 useEffect(()=>{
  const abort=new AbortController();
  setDigest(undefined);
  setFailed(false);
  void api.request('/jobs/{id}/quality',{pathParams:{id:job.id},signal:abort.signal})
   .then(reportView).then(report=>{
    if(abort.signal.aborted)return;
    if(report.current_revision&&report.state==='review'&&report.recovery.job_status==='paused'&&report.digest)
     setDigest(report.digest);
    else setFailed(true);
   }).catch(()=>{if(!abort.signal.aborted)setFailed(true);});
  return()=>abort.abort();
 },[api,job.id,attempt]);
 return <li className="rendition-entry" id={`audio-job-${job.id}`} tabIndex={-1} data-job-id={job.id} data-status={job.status}>
  <div className="p0-version review-version">
   <span className="grow"><b>{job.model_display_name}</b><small>{label} · 待复核试听</small></span>
   {failed?<p role="alert">试听暂不可用。<Button onClick={()=>retry(n=>n+1)}>重试试听</Button></p>:
    digest?<ReviewAudio id={job.id} digest={digest} label={`试听 ${label} · ${job.model_display_name}`}
     onPlaying={()=>setFailed(false)} onError={()=>setFailed(true)}/>:<small role="status">正在读取试听信息…</small>}
   <div className="review-actions"><QualityLink job={job}/><Button disabled={busy} onClick={cancel}>取消任务</Button></div>
  </div>
 </li>;
}
