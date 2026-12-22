import {AudioDownload} from '../../ui/AudioDownload';
import { recoverHiddenFocus } from '../../ui/hiddenControlFocus';
import {sectionPlayLabel} from './entry-copy';
import {useEffect,useLayoutEffect,useRef,useState,type MouseEvent as ReactMouseEvent} from 'react';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {TimelineScrubber} from '../../ui/Scrubber';
import {BookCover} from '../../ui/BookCover';
import {sectionUrl} from '../library/data';
import {GenerateSheet} from '../tts/GenerateSheet';
import {usePreferences} from '../reading/PreferencesProvider';
import {navigateToPlayerSection} from '../reading/read-along-locate';
import {usePlayer,usePlayerState} from './PlayerProvider';
import {factoryJobSynthesizing,isFactoryJob} from '../tts/factory';
import {jobPresentation} from '../queue/data';
import {PlayerFull} from './PlayerFull';
import {readDockMinimized,saveDockMinimized} from './dock-preference';
import './PlayerDock.css';
export const clock=(n:number)=>`${Math.floor(Math.max(0,n)/60)}:${String(Math.floor(Math.max(0,n)%60)).padStart(2,'0')}`;
export type RateProps={rate:(n:number)=>void;retryRate:()=>void;rateBusy:boolean;rateError:string};
export function PlayerFeedback({rateError,rateBusy,retryRate,full=false}:Pick<RateProps,'rateError'|'rateBusy'|'retryRate'>&{full?:boolean}){
 const p=usePlayer(),s=usePlayerState(),{ready:preferencesReady}=usePreferences();
 if(s.phase==='waiting_next'||!s.error&&!rateError)return null;
 // Before preferences are ready, the engine waits at its preference-read gate.
 const actionable=!full||!s.error||!preferencesReady;
 return <><p className="p0-notice" role="status">{s.error||rateError}{actionable&&<Button disabled={!s.error&&rateBusy} title={!s.error&&rateBusy?'正在重试设置，请稍候':undefined} onClick={()=>s.error?p.retry():retryRate()}>重试</Button>}</p>{full&&s.error&&rateError&&<p className="p0-notice" role="status">{rateError}<Button disabled={rateBusy} title={rateBusy?'正在重试设置，请稍候':undefined} onClick={retryRate}>重试</Button></p>}</>;
}
export function PlayerOptions({rate,rateBusy,full=false}:RateProps&{full?:boolean}){const p=usePlayer(),s=usePlayerState();return <div className={`player-options${full?' player-options-full':''}`}><label><b>{s.rate}×{full?' 倍速':''}</b><span>速度</span><select aria-label="播放速度" disabled={rateBusy} title={rateBusy?'正在读取或保存设置':undefined} value={s.rate} onChange={e=>rate(Number(e.target.value))}>{Array.from({length:51},(_,i)=>Number((0.5+i*0.05).toFixed(2))).map(n=><option key={n} value={n}>{n}×{[0.8,1,1.25,1.5,2].includes(n)?' · 常用':''}</option>)}</select></label><label><b><Icon name="sleep"/>{full?'定时：':''}<i>{s.sleep?s.sleep.kind==='end'?'本节':`${Math.max(0,Math.ceil((s.sleep.deadline-Date.now())/60000))} 分钟`:'关'}</i></b><span>睡眠定时</span><select aria-label="睡眠定时" value={s.sleep?s.sleep.kind==='end'?'end':s.sleep.minutes:'off'} onChange={e=>p.setSleep(e.target.value)}><option value="off">关闭</option><option value="end" disabled={!s.rendition} title={!s.rendition?'请先选择可播放的音频':undefined}>本节结束时</option>{[15,30,45,60].map(n=><option key={n} value={n}>{n} 分钟</option>)}</select></label>{s.rendition&&<AudioDownload id={s.rendition.id} label={s.queue[s.index]?.title??s.rendition.voice_display_name}/>}</div>;}
export function PlayerTimeline({full=false,mobile=false,suspended=false}:{full?:boolean;mobile?:boolean;suspended?:boolean}){
 const p=usePlayer(),s=usePlayerState(),generation=p.selectionGeneration;
 const disabled=suspended||!s.duration||s.phase==='loading'||s.phase==='waiting_next';
 return <fieldset className={`player-timeline${mobile?' player-mobile-timeline':''}`} disabled={disabled}>
  <div className="player-slider"><TimelineScrubber key={`${generation}-${s.rendition?.id}`} label="播放进度" value={Math.min(s.position,s.duration)} max={s.duration||1} disabled={disabled} format={clock}
   valueText={`${clock(s.position)} / ${clock(s.duration)}`} onDragging={active=>p.setTimelineDragging(active)}
   onChange={(n,keyboard)=>{if(generation===p.selectionGeneration)p.seek(n,{keyboard});}}/></div>
  {!mobile&&<span><span>{clock(s.position)}</span><span>{clock(s.duration)}</span></span>}
 </fieldset>;
}
export function PlayerTransport({full=false}:{full?:boolean}){const p=usePlayer(),s=usePlayerState(),disabled=s.phase==='loading'||!s.rendition||s.phase==='waiting_next';return <div className="player-transport">{full&&<Button variant="icon" aria-label="上一节" disabled={s.index<=0||s.phase==='loading'} title={s.index<=0?'已经是第一节':undefined} onClick={()=>void p.advance(-1)}><Icon name="previous"/></Button>}<Button variant="icon" className="player-desktop" aria-label="后退 15 秒" disabled={disabled} title={disabled?'请先选择可播放的音频':undefined} onClick={()=>p.seek(s.position-15)}><Icon name="rewind15"/></Button><Button className="player-play" data-playing={s.phase==="playing"} variant="primary" aria-label={s.phase==='playing'?'暂停':'播放'} disabled={s.phase==='loading'||s.phase==='waiting_next'} title={s.phase==='loading'?'正在读取音频':s.phase==='waiting_next'?'请先生成或跳过这一节':undefined} onClick={()=>p.toggle()}><Icon name={s.phase==='playing'?'pause':'play'}/></Button><Button variant="icon" className="player-desktop" aria-label="前进 15 秒" disabled={disabled} title={disabled?'请先选择可播放的音频':undefined} onClick={()=>p.seek(s.position+15)}><Icon name="forward15"/></Button>{full&&<Button variant="icon" aria-label="下一节" disabled={s.index>=s.queue.length-1||s.phase==='loading'} title={s.index>=s.queue.length-1?'已经是最后一节':undefined} onClick={()=>void p.advance()}><Icon name="next"/></Button>}</div>;}
export function PlayerWaiting({generate}:{generate:()=>void}){const p=usePlayer(),s=usePlayerState(),track=s.queue[s.index];
 if(s.phase!=='waiting_next')return null;
 const job=s.waiting?.active_jobs.find(j=>j.status==='running')??s.waiting?.active_jobs.find(j=>['queued','retry_wait'].includes(j.status));
 const factoryJob=job&&isFactoryJob(job)?jobPresentation(job):null;
 const active=!!job&&(job.status==='running'||(isFactoryJob(job)&&factoryJobSynthesizing(job)));
 const kind=s.error?'error':s.ready?'ready':active?'running':job?'queued':'missing';
 const factoryCopy=factoryJob?`${factoryJob.title}${factoryJob.right&&!factoryJob.title.includes(factoryJob.right)?` ${factoryJob.right}`:''}`:'';
 const title=track?.title??'',notice=kind==='error'?`没能读取下一节「${title}」的状态`:kind==='ready'?'下一节已生成':kind==='running'?(factoryJob?`下一节「${title}」${factoryCopy.startsWith('正在')?factoryCopy:`正在生成　${factoryCopy}`}`:`下一节「${title}」正在生成　${job!.chunks_done} / ${job!.chunks_total} 块`):kind==='queued'?(factoryJob?`下一节「${title}」${factoryCopy}`:`下一节「${title}」还在排队${job!.position===null?'':`，第 ${job!.position} 位`}`):`下一节「${title}」还没有音频`;
 const skip=<Button className="player-notice-action" onClick={()=>void p.advance()}>跳过这一节</Button>,retry=<Button className="player-notice-action player-notice-retry" aria-disabled={s.checking} onClick={()=>{if(!s.checking)void p.recheck();}}>{s.checking?'正在检查…':'重试'}</Button>;
 return <div className={`p0-notice player-waiting ${kind}`} role="status" data-waiting-state={kind}><Icon name={kind==='error'?'warning':kind==='ready'?'check':'clock'}/><span className="grow">{notice}</span><span className="player-notice-actions">{kind==='ready'?<Button className="player-notice-action" aria-disabled={s.checking} onClick={()=>{if(!s.checking)void p.recheck(true);}}>继续播放</Button>:kind==='error'?<>{retry}{skip}</>:kind==='missing'?<><Button className="player-notice-action" onClick={generate}>生成</Button>{skip}{retry}</>:skip}</span></div>;
}
export function PlayerDock(props:RateProps){
 const [minimized,setMinimized]=useState(readDockMinimized),dock=useRef<HTMLElement>(null),toggleControl=useRef<HTMLButtonElement>(null),restoreFocus=useRef(false);
 const minimize=(value:boolean)=>{saveDockMinimized(value);restoreFocus.current=true;setMinimized(value);};
 const [rejoin,setRejoin]=useState<(()=>void)|null>(null);
 useEffect(()=>{
  const change=(event:Event)=>setRejoin(()=>(event as CustomEvent<(()=>void)|null>).detail);
  window.addEventListener('taleshelf:read-along-rejoin',change);
  return()=>window.removeEventListener('taleshelf:read-along-rejoin',change);
 },[]);
 const p=usePlayer(),s=usePlayerState(),[expanded,setExpanded]=useState(false),[generate,setGenerate]=useState(false),track=s.queue[s.index];
 useEffect(()=>{if(s.phase==='idle'){setExpanded(false);setGenerate(false);}},[s.phase]);
 useLayoutEffect(()=>{
  if(restoreFocus.current){toggleControl.current?.focus({preventScroll:true});restoreFocus.current=false;}
 },[minimized]);
 useLayoutEffect(()=>{
  const node=dock.current;if(!node)return;
  const root=document.documentElement;
  const measure=()=>{
   recoverHiddenFocus(node, active => active.matches('[role="slider"]') ? '[role="slider"]' : '.player-expand');
   // Include the actual bottom offset, including the phone safety inset.
   const clearance=node.getBoundingClientRect().height+(parseFloat(getComputedStyle(node).bottom)||0);
   const value=`${clearance}px`;
   if(root.style.getPropertyValue('--dock-clearance')===value)return;
   window.dispatchEvent(new Event('taleshelf:dock-clearance-before'));
   root.style.setProperty('--dock-clearance',value);
   window.dispatchEvent(new Event('taleshelf:dock-clearance-after'));
  };
  const observer=new ResizeObserver(measure);observer.observe(node);
  // Entering the reader removes the mobile nav. The player moves without
  // changing size, so a ResizeObserver on the player alone misses this.
  const layout=new MutationObserver(measure);
  // Permission screens replace the shell while the player remains mounted.
  // Watch only siblings of the dock and rebind to the current shell.
  const bindShell=()=>{
   layout.disconnect();
   layout.observe(root,{attributes:true,attributeFilter:['data-site-style']});
   const shell=document.querySelector('.p0-app');
   if(shell)layout.observe(shell,{childList:true,attributes:true,attributeFilter:['data-page','class']});
   measure();
  };
  const siblings=new MutationObserver(bindShell);
  if(node.parentElement)siblings.observe(node.parentElement,{childList:true});
  bindShell();
  window.visualViewport?.addEventListener('resize',measure);
  window.addEventListener('resize',measure);
  return()=>{window.visualViewport?.removeEventListener('resize',measure);siblings.disconnect();layout.disconnect();observer.disconnect();window.removeEventListener('resize',measure);root.style.removeProperty('--dock-clearance');};
 },[s.phase==='idle']);
 if(s.phase==='idle')return null;
 const sectionHref=s.book&&track?sectionUrl(s.book.id,track.chapterId,track.id):null;
 const subtitle=s.rendition?s.phase==='ready'?`${sectionPlayLabel({position_ms:p.resumeDisplayPosition*1000,completed:false})} · ${s.rendition.voice_display_name}`:`${s.rendition.voice_display_name} · ${s.rendition.model_display_name}`:s.phase==='loading'?'正在读取音频…':s.book?.title;
 const openSection=(event:ReactMouseEvent<HTMLAnchorElement>)=>{
  if(event.defaultPrevented||event.button!==0||event.metaKey||event.ctrlKey||event.shiftKey||event.altKey)return;
  event.preventDefault();
  const live=p.snapshot(),liveTrack=live.queue[live.index];
  if(!live.book||!liveTrack)return;
  const result=navigateToPlayerSection({bookId:live.book.id,chapterId:liveTrack.chapterId,sectionId:liveTrack.id,renditionId:live.rendition?.id??null},()=>p.snapshot());
  if(result==='same-noop')requestAnimationFrame(()=>{if(!document.querySelector('dialog[open]'))document.getElementById('main')?.focus({preventScroll:true});});
 };
 return <><section ref={dock} className={`p0-player${minimized?" player-minimized":""}`} aria-label="播放器">{minimized?<div className="player-mini">{rejoin&&<button type="button" className="rl-rejoin player-float" onClick={rejoin}><Icon name="wave"/>回到朗读位置</button>}<button ref={toggleControl} type="button" className="player-float" aria-label="打开播放条" onClick={()=>minimize(false)}><Icon name="headphones"/>打开播放条</button></div>:<>{rejoin&&<div className="rl-rejoin-row"><button type="button" className="rl-rejoin player-float" onClick={rejoin}><Icon name="wave"/>回到朗读位置</button></div>}<PlayerWaiting generate={()=>setGenerate(true)}/><PlayerFeedback {...props}/><div className="p0-capsule" data-playing={s.phase==="playing"}><Button variant="icon" className="player-expand" aria-label="展开播放器" onClick={()=>setExpanded(true)}><BookCover compact title={s.book?.title??'听书架'} src={s.book?.cover_url??undefined}/></Button>{sectionHref?<a href={sectionHref} className="title player-title-link" aria-label={`前往正文：${track!.title}`} title="前往正在播放的正文位置" onClick={openSection}><span className="player-title-row"><b>{track!.title}</b><Icon name="arrow"/></span><small>{subtitle}</small></a>:<div className="title"><b>{s.phase==='loading'?'正在读取…':'无法读取音频'}</b><small>{subtitle}</small></div>}<PlayerTransport/><Button variant="icon" className="player-chevron" aria-label="展开播放器" onClick={()=>setExpanded(true)}><Icon name="chevron"/></Button><div className="player-desktop player-dock-timeline"><PlayerTimeline suspended={expanded}/></div><div className="player-desktop"><PlayerOptions {...props}/></div><Button ref={toggleControl} variant="secondary" className="player-collapse" aria-label="收起播放条" onClick={()=>minimize(true)}><span>收起</span><Icon name="collapse"/></Button><PlayerTimeline mobile suspended={expanded}/></div></>}</section>{expanded&&<PlayerFull {...props} close={()=>setExpanded(false)} generate={()=>{setExpanded(false);setGenerate(true);}}/>}{generate&&s.book&&track&&<GenerateSheet api={pApi(p)} bookId={s.book.id} sectionId={track.id} title={track.title} onClose={()=>setGenerate(false)} onQueued={()=>{setGenerate(false);void p.recheck();}}/>}</>;
}
// Keep generation on the same authenticated client as the player.
function pApi(p:ReturnType<typeof usePlayer>){return p.client;}
