import {useState} from 'react';
import {ReviewAudio} from './ReviewAudio';
import type {Api} from '../library/data';
import type {Job} from '../queue/data';
import {Button} from '../../ui/Button';
import {Banner} from '../../ui/Banner';
import {VoiceSource,useVoiceSource} from './VoiceSource';
import {useQualityConsent} from './QualityConsent';
import {eligibleSegment,canReplace,segmentLabel,repairAction,quoteView,type Action,type Choice,type Defect,type Quote,type Report} from './quality';

type Props={api:Api;job:Job;report:Report;locked:boolean;send:(body:Action,version?:number,quoted?:(value:unknown)=>void)=>Promise<void>};
const missing=(job:Job)=>(job.planner_version==='cosy-zh-v2'||job.planner_version==='vs-zh-v2')?'漏读或错读':'漏读';
const extra=(job:Job)=>(job.planner_version==='cosy-zh-v2'||job.planner_version==='vs-zh-v2')?'复读或多读':'复读';
function Repair({api,report:v,locked,send,job}:Props){
 const r=v.recovery,retry=r.needs_reauthorization;
 const [index,setIndex]=useState(''),[defect,setDefect]=useState<Defect|''>('');
 const segment=index===''?undefined:r.segments[Number(index)];
 const body=repairAction(v,segment,defect||undefined);
 const scope=body?JSON.stringify(body):'';
 const [accepted,setAccepted]=useState('');
 const consent=useQualityConsent(api,scope,'修复后本节',locked);
 return <section>
  <h3>{retry?'重新授权本轮修复':'确认异常并修复原段'}</h3>
  {retry?<Banner kind="warn">上次合成可能已经计费。重新授权可能重复收费，不重置预算。</Banner>:<>
   <p>按原稿合成时的分段和字位核对，标点与空白也计入。请试听后自行选择异常所在段。</p>
   <label className="p0-label">原始段<select className="p0-select" value={index} onChange={e=>{setIndex(e.target.value);setAccepted('');}}>
    <option value="">请选择异常所在原段</option>
    {r.segments.map((s,i)=><option disabled={!eligibleSegment(v,s)} key={s.start_char} value={i}>{s.safe_cut===false?'切点不可信 · ':''}{segmentLabel(s,i)} · 已修复 {s.rounds}/{r.round_limit} 轮</option>)}
   </select></label>
   <label className="p0-label">试听确认的异常<select className="p0-select" value={defect} onChange={e=>{setDefect(e.target.value as Defect);setAccepted('');}}>
    <option value="">请选择</option><option value="missing">{missing(job)}</option><option value="repeat">{extra(job)}</option>
   </select></label>
  </>}
  {body?<><label className="p0-check"><input type="checkbox" checked={accepted===scope} onChange={e=>setAccepted(e.target.checked?scope:'')}/>
   <span>确认 {segmentLabel(body.approval,r.segments.findIndex(s=>s.start_char===body.approval.start_char))} {body.approval.defect==='missing'?missing(job):extra(job)}，同意由 {job.provider_label} 使用 {job.model_display_name} · {job.preset_name??job.voice_display_name} 重新合成该段并承担额外费用，金额未知。预算不足将停止任务。</span></label>
   {consent.control}
   <Button disabled={locked||accepted!==scope||!consent.version} onClick={()=>send(body,consent.version)}>{retry?'继续本轮修复':'修复原段并复检整节'}</Button></>:retry&&<p>缺少本轮修复记录，请重新读取报告。</p>}
 </section>;
}

function Retry({api,report:v,locked,send}:Props){
 const consent=useQualityConsent(api,JSON.stringify([v.requests,v.digest]),'重试质检的本节',locked);
 return <section><h3>质检暂不可用</h3><p>识别失败不代表朗读异常。未确认的窗口可能重复计费，配置版本变化会从头检查。</p>
  {consent.control}
  <Button disabled={locked||!consent.version} onClick={()=>send({action:'retry',digest:v.digest!,requests:v.requests},consent.version)}>授权并重试识别</Button>
 </section>;
}

function Replacement({api,job,report:v,locked,send}:Props){
 const [estimate,setEstimate]=useState<{choice:Choice;quote:Quote;label:string}|null>(null);
 const picker=useVoiceSource(api,job.book_id??'',locked||!!estimate,v);
 const [full,setFull]=useState(false),[upload,setUpload]=useState(false);
 const consent=useQualityConsent(api,estimate?.quote.quote??'','新任务',locked,!!estimate);
 const q=estimate?.quote;
 const model=picker.personal?picker.model?.model_key:picker.presets.preset?.model_key;
 function quote(){
  if(!picker.payload||!model||!picker.version)return;
  const choice={...picker.payload,selection_version:picker.version,section_revision_id:v.section_revision_id};
  const label=picker.label??'';
  void send({action:'quote',choice},undefined,value=>setEstimate({choice,quote:quoteView(value,model,picker.personal),label}));
 }
 return <section>
  <h3>换模型重新生成</h3>
  <p>原模型 {job.provider_label} · {job.model_display_name}（{v.model_key}），原声音 {job.preset_name??job.voice_display_name}。只重做这一整节，新任务独立于原批次，不修改本书默认声音。</p>
  {!estimate?<><VoiceSource source={picker}/><Button disabled={!picker.payload||locked} onClick={quote}>核对整节范围与费用</Button></>:q&&<>
   <p role="status">{q.provider_id!==v.provider_id?'将更换服务商。':''}正文接收方 {q.provider_label}（v{q.provider_version}），模型 {q.model_key}，新声音 {estimate.label}。声音可能变化。</p>
   {q.reference_upload_possible?<label className="p0-check"><input type="checkbox" checked={upload} onChange={e=>setUpload(e.target.checked)}/>同意在需要时将参考录音、语言和逐字稿上传至 {q.provider_label}</label>:<p>使用公共预设，不上传个人参考音。</p>}
   <label className="p0-check"><input type="checkbox" checked={full} onChange={e=>setFull(e.target.checked)}/>确认重新合成整节 {q.characters} 字，承担可能产生的费用，金额未知。</label>
   {consent.control}
   <div className="quality-buttons">
    <Button disabled={locked} onClick={()=>{setEstimate(null);setFull(false);setUpload(false);}}>重新选择声音</Button>
    <Button variant="primary" disabled={locked||!full||!consent.version||q.reference_upload_possible!==upload}
     onClick={()=>send({action:'regenerate',choice:estimate.choice,quote:q.quote,confirm_reference_upload:upload,confirm_full_section_and_charges:true},consent.version)}>独立生成这一节</Button>
   </div>
  </>}
 </section>;
}

function Review(props:Props){
 const {report:v,job,send,locked}=props;
 const [verdict,setVerdict]=useState<Defect|'approve'|''>('');
 const [failed,setFailed]=useState(false),[heard,setHeard]=useState(!v.source_id);
 return <>
  <section><h3>待复核试听</h3><p>管理员也可以下载待复核音频。</p>
   <ReviewAudio id={job.id} digest={v.digest!} label="私下试听待复核音频"
    onPlaying={()=>{setHeard(true);setFailed(false);}} onError={()=>{setFailed(true);setHeard(!v.source_id);}}/>
   {failed&&<p role="alert">试听暂不可用，请重新读取报告。</p>}
   {v.source_id&&v.recovery.generation===0?<p>请先试听原版。确认正常将结束检查。修复后另存新版，默认选择与进度不变。</p>:<p>确认正常可放行。选择终止会放弃候选音频，无法再修复。</p>}
   <label className="p0-label">不修复时的裁决<select className="p0-select" value={verdict} onChange={e=>setVerdict(e.target.value as typeof verdict)}>
    <option value="">请先试听</option><option value="approve">正常，放行</option>
    <option value="missing">确认{missing(props.job)}，终止且不发布</option><option value="repeat">确认{extra(props.job)}，终止且不发布</option>
   </select></label>
   <Button disabled={!verdict||locked||!heard} onClick={()=>verdict&&send({action:verdict,digest:v.digest!,requests:v.requests})}>{verdict==='approve'?'确认放行':'确认裁决'}</Button>
  </section>
  {v.current_revision&&v.recovery.provider_version&&v.recovery.segments.length?(heard?<Repair {...props}/>:<p>试听后可选择异常原段。</p>):<p>此任务没有可用的原段修复授权。</p>}
 </>;
}

export function QualityActions(props:Props){
 const {report:v,job,send}=props,r=v.recovery;
 if(!v.current_revision&&!(v.source_id&&r.generation===0))return <Banner>正文已更新。这里只显示原修订报告，不能对新版套用旧位置或重做旧稿。</Banner>;
 if(v.state==='invalidated'||r.job_status==='canceled')return null;
 if(r.exhausted)return canReplace(v)?<Replacement {...props}/>:null;
 if(r.job_status!=='paused')return null;
 if(r.batch_hold)return job.batch_id?<section><p>同批相邻节已耗尽修复预算。解除后沿用原声音和授权，仅恢复本节。</p>
  <Button disabled={props.locked} onClick={()=>send({action:'release',batch_id:job.batch_id!})}>仅解除本节暂停</Button></section>:null;
 if(r.needs_reauthorization)return <Repair {...props}/>;
 if(!v.digest)return null;
 if(v.state==='review')return <Review key={JSON.stringify([job.id,v.digest,r.generation,v.requests])} {...props}/>;
 return v.state==='unavailable'||v.state==='reserved'?<Retry {...props}/>:null;
}
