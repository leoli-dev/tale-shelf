import {createContext,useContext,useEffect,useRef,useState,type ReactNode} from 'react';
import {Banner} from '../../ui/Banner';
import type {components} from '../../api/schema';
export type DemoClip=components['schemas']['DemoClip'];
type Preview={playing:string|null;failed:string|null;reserve:(owner:symbol)=>number;play:(clip:DemoClip,owner:symbol,reserved:number)=>Promise<void>;stop:(owner?:symbol,clipId?:string)=>void;notice:string;setNotice:(message:string,owner?:symbol,clipId?:string|null)=>void;clearNotice:(owner:symbol,clipId:string|null)=>void};
const Context=createContext<Preview|null>(null);
export function useDemo(){const value=useContext(Context);if(!value)throw Error('缺少试听播放器');return value;}
export function DemoNotice(){const {notice}=useDemo();return notice?<Banner icon="clock">{notice}</Banner>:null;}
export function DemoProvider({children,pauseMain}:{children:ReactNode;pauseMain:()=>void}){
 const audio=useRef<HTMLAudioElement>(null),intent=useRef(0),mediaIntent=useRef<number|null>(null),owner=useRef<symbol|null>(null),selected=useRef<string|null>(null),[playing,setPlaying]=useState<string|null>(null),[failed,setFailed]=useState<string|null>(null),[notice,setNoticeState]=useState('');
 const noticeOwner=useRef<symbol|null>(null),noticeClip=useRef<string|null|undefined>(undefined);
 function setNotice(message:string,control?:symbol,clipId?:string|null){noticeOwner.current=control??null;noticeClip.current=clipId;setNoticeState(message);}
 function clearNotice(control:symbol,clipId:string|null){if(noticeOwner.current===control&&noticeClip.current===clipId)setNotice('');}
 function stop(control?:symbol,clipId?:string){if(control!==undefined&&owner.current!==control)return;if(clipId!==undefined&&(selected.current!==clipId||mediaIntent.current===null))return;intent.current++;mediaIntent.current=null;owner.current=null;audio.current?.pause();if(clipId!==undefined){selected.current=null;audio.current?.removeAttribute('src');audio.current?.load();}setPlaying(null);}
 function reserve(control:symbol){stop();owner.current=control;return intent.current;}
 async function play(clip:DemoClip,control:symbol,n:number){const element=audio.current;if(!element||!clip.file_url||intent.current!==n||owner.current!==control)return;mediaIntent.current=n;element.pause();setPlaying(null);pauseMain();selected.current=clip.id;element.src=clip.file_url;setNotice('');setFailed(null);try{await element.play();if(intent.current===n)setPlaying(clip.id);else if(mediaIntent.current===null)element.pause();}catch{if(intent.current===n){mediaIntent.current=null;owner.current=null;setPlaying(null);setFailed(clip.id);setNotice('试听暂时无法播放，请重试。',control,clip.id);}}}
 useEffect(()=>{const element=audio.current;return()=>{intent.current++;mediaIntent.current=null;owner.current=null;element?.pause();element?.removeAttribute('src');element?.load();};},[]);
 useEffect(()=>{
  function started(event:Event){
   const next=event.target;
   if(!(next instanceof HTMLAudioElement))return;
   if(next!==audio.current)stop();
   if(next.hasAttribute('data-review-audio'))pauseMain();
   document.querySelectorAll<HTMLAudioElement>('audio[data-review-audio]').forEach(el=>{
    if(el!==next&&!el.paused)el.pause();
   });
  }
  document.addEventListener('play',started,true);
  return()=>document.removeEventListener('play',started,true);
 },[pauseMain]);
 return <Context.Provider value={{playing,failed,reserve,play,stop,notice,setNotice,clearNotice}}>{children}<audio ref={audio} data-preview-audio preload="none" hidden onEnded={()=>setPlaying(null)} onPause={()=>setPlaying(null)} onError={()=>{if(mediaIntent.current===null||mediaIntent.current!==intent.current)return;setPlaying(null);setFailed(selected.current);setNotice('试听暂时无法播放，请重试。',owner.current??undefined,selected.current);}}/></Context.Provider>;
}
