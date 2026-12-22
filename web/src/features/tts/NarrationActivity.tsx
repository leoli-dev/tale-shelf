import {useState} from 'react';
import type {components} from '../../api/schema';
import {Button} from '../../ui/Button';
import {Progress} from '../../ui/Progress';
import {duration} from '../queue/data';

type Report=components['schemas']['NarrationReport'];
export type Resolution='pause'|'review'|'existing';
const requestNames={planning:'规划与注音',asr:'转写',tone:'声调检测',analysis:'文字分析',comparison:'版本比较',listening:'音频听审'};
const keys=Object.keys(requestNames) as (keyof typeof requestNames)[];
const count=(v:number)=>Number.isSafeInteger(v)&&v>=0;

export function validActivity({summary:s,activity:a}:Report){
  const f=s.finishing;
  if(s.quick!==undefined&&typeof s.quick!=='boolean')return false;
  if(f!==undefined&&(!f||s.phase!=='finishing'||![f.scheduled,f.remaining,f.held].every(count)
    ||f.remaining>f.scheduled||f.scheduled>s.checked||f.remaining>f.held||f.held>s.checked))return false;
  if(a===undefined)return true;
  if(!a||!['running','queued','retry_wait','paused','completed','failed','canceled'].includes(a.status)
    ||![null,'pause','cancel'].includes(a.control)
    ||![a.audio_ms,a.elapsed_ms,a.paused_at_ms].every(x=>x===null||count(x))
    ||a.parts_ms!=null&&!count(a.parts_ms)
    ||a.remaining_max!==undefined&&(!a.remaining_max||!f||!count(a.remaining_max.requests)||!count(a.remaining_max.tts)
      ||!count(s.requests+a.remaining_max.requests))
    ||a.paused_at_ms!==null&&(a.status!=='paused'||a.control||!f?.remaining))return false;
  return keys.every(k=>count(a.requests?.[k]))&&keys.reduce((sum,k)=>sum+a.requests[k],0)===s.requests;
}

export function Activity({report,locked,stage,apply}:{
  report:Report;locked:boolean;stage:string;apply:(action:Resolution)=>void;
}){
  const [choice,setChoice]=useState<Exclude<Resolution,'pause'>>();
  const {activity:a,summary:s}=report,f=s.finishing;
  if(!a)return null;
  const selecting=!!f?.remaining;
  const confirming=a.paused_at_ms!==null&&!!choice;
  const max=a.remaining_max;
  const active=a.status==='running'||a.status==='queued';
  const waiting=a.control==='pause'?'正在暂停，等待当前请求返回':a.control==='cancel'?'正在取消':'';
  const label=a.status==='running'?f&&!selecting?(f.held?'准备转入待复核':'正在合并音频'):stage:
    {paused:s.phase==='review'?'等待手动复核':'已暂停',queued:'排队中',retry_wait:'等待重试',
      completed:'音频已合并',failed:'生成失败',canceled:'已取消'}[a.status];
  return <section className="narration-stage" aria-label="朗读进度">
    <div className="stage-title" role="status">
      <strong>{waiting||label}</strong>
      {selecting&&<span>已选 {f.scheduled-f.remaining} / {f.scheduled} 段</span>}
    </div>
    {selecting&&!confirming&&<>
      <Progress label="存疑段择优进度" value={100*(f.scheduled-f.remaining)/f.scheduled}/>
      <p>首轮检查已完成。{a.status==='running'&&s.current_part&&<>正在处理原文第 {s.current_part} 段，</>}还需择优 {f.remaining} 段。
        {f.held>f.remaining?<>另有 {f.held-f.remaining} 段需手动复核。</>:'选完后自动合并。'}</p>
      {max&&<p>{max.requests||max.tts?<>检测及规划已有 {s.requests} 次，按当前授权最多再增加 {max.requests} 次，合计不超过 {s.requests+max.requests} 次。另可补读至多 {max.tts} 次。</>:
        '本轮不会再发新请求，剩余片段只用现有结果择优。'}</p>}
    </>}
    {s.quick&&!confirming&&<p>快速检查 · 收尾不再补读或逐段调用文字模型。</p>}
    {!confirming&&a.elapsed_ms!==null&&<p>自启动起 {duration(a.elapsed_ms)}（含暂停）
      {a.audio_ms?<> · 音频 {duration(a.audio_ms)} · 耗时为音频时长的 {(a.elapsed_ms/a.audio_ms).toFixed(2)} 倍</>:
        a.parts_ms?<> · 合并前片段共 {duration(a.parts_ms)} · 当前耗时约为片段时长的 {(a.elapsed_ms/a.parts_ms).toFixed(2)} 倍</>:null}
    </p>}
    {selecting&&active&&!waiting&&<>
      <Button disabled={locked} onClick={()=>apply('pause')}>暂停自动择优</Button>
      <p>暂停后可转手动复核，或仅用已检查的录音完成。已发出的请求仍可能计费。</p>
    </>}
    {a.paused_at_ms!==null&&f&&<>
      {!choice?<div className="stage-actions">
        <Button disabled={locked} onClick={()=>setChoice('review')}>转手动复核</Button>
        <Button disabled={locked} onClick={()=>setChoice('existing')}>仅用已有录音完成</Button>
      </div>:<>
        <p>{choice==='review'?<>把剩余 {f.held} 段转到「待复核」，逐段试听并选择版本。</>:
          <>对剩余授权的 {f.remaining} 段按本地检测结果择优，可能保留疑点。没有可用版本或仍有未授权的片段时会转入待复核，否则自动合并。</>}
          已选版本不变，不再补读或调用模型。</p>
        <div className="stage-actions">
          <Button disabled={locked} onClick={()=>setChoice(undefined)}>返回</Button>
          <Button disabled={locked} variant="primary" onClick={()=>apply(choice)}>{choice==='review'?'确认转手动':'确认用已有录音完成'}</Button>
        </div>
      </>}
      {!choice&&<p>若要按原方案继续，请关闭报告，在队列中选择「继续」。</p>}
    </>}
  </section>;
}

export function RequestCounts({activity}:Pick<Report,'activity'>){
  if(!activity)return null;
  return <dl className="narration-counts">{keys.map(k=>
    <div key={k}><dt>{requestNames[k]}</dt><dd>{activity.requests[k]} 次</dd></div>
  )}</dl>;
}
