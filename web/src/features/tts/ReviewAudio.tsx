import {AudioDownload} from '../../ui/AudioDownload';
import {useLayoutEffect,useRef,useState} from 'react';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {Scrubber} from '../../ui/Scrubber';

type Props={id:string;digest:string;label:string;onError:()=>void} & (
 {narration:true;take?:{part:number;attempt:number;duration_ms:number};onEnded:()=>void;onPlaying?:never} | {narration?:false;take?:never;onPlaying:()=>void;onEnded?:never}
);
export function ReviewAudio({id,digest,label,onPlaying,onEnded,onError,narration,take}:Props){
 const audio=useRef<HTMLAudioElement>(null);
 useLayoutEffect(()=>{
  const el=audio.current;
  return()=>el?.pause();
 },[id,digest,narration,take?.part,take?.attempt]);
 const src=take?`/api/v1/narration-reviews/${encodeURIComponent(id)}/${take.part}/${take.attempt}/${encodeURIComponent(digest)}`:narration?`/api/v1/jobs/${encodeURIComponent(id)}/narration/${encodeURIComponent(digest)}/preview`:`/api/v1/jobs/${encodeURIComponent(id)}/quality/${encodeURIComponent(digest)}/preview`;
 if(take)return <TakePlayer key={src} src={src} label={label} seconds={take.duration_ms/1000} onEnded={onEnded} onError={onError}/>;
 return <><audio ref={audio} data-preview-audio data-review-audio controls preload="none"
  aria-label={label} onPlaying={onPlaying} onEnded={onEnded} onError={onError}
  src={src}/>{!narration&&<AudioDownload id={id} src={src} label={label} text/>}</>;
}

const time=(seconds:number)=>Math.floor(seconds/60)+':'+String(Math.floor(seconds%60)).padStart(2,'0');
function TakePlayer({label,src,seconds,onEnded,onError}:{
 label:string;src:string;seconds:number;onEnded:()=>void;onError:()=>void;
}){
 const ref=useRef<HTMLAudioElement>(null);
 const [at,setAt]=useState(0),[playing,setPlaying]=useState(false),[failed,setFailed]=useState(false);
 const [duration,setDuration]=useState(seconds),[ended,setEnded]=useState(false);
 useLayoutEffect(()=>{const el=ref.current;return()=>el?.pause();},[]);
 function fail(){setPlaying(false);setFailed(true);onError();}
 function toggle(){
  const el=ref.current;
  if(!el)return;
  if(!el.paused){el.pause();return;}
  if(failed){setFailed(false);el.load();}
  if(el.ended)el.currentTime=0;
  void el.play().catch(e=>{if(ref.current===el&&e?.name!=='AbortError')fail();});
 }
 const action=failed?'重试':playing?'暂停':ended?'重播':at>0?'继续':'试听';
 return <div className="review-player">
  <audio ref={ref} data-preview-audio data-review-audio hidden preload="none" src={src} aria-label={label}
    onPlay={()=>{setPlaying(true);setEnded(false);}} onPause={()=>setPlaying(false)}
    onLoadedMetadata={e=>{const d=e.currentTarget.duration;if(Number.isFinite(d)&&d>0)setDuration(d);}}
    onTimeUpdate={e=>setAt(e.currentTarget.currentTime)}
    onEnded={()=>{setEnded(true);setPlaying(false);setAt(duration);onEnded();}} onError={fail}/>
  <Button aria-label={action+' '+label} onClick={toggle}><Icon name={failed?'refresh':playing?'pause':'play'}/>{action}</Button>
  {failed?<span role="alert">无法播放，请重试或刷新列表。</span>:<div>
    <Scrubber label={label+' 播放进度'} value={Math.min(at,duration)} max={duration} step={0.1}
      valueText={time(at)+' / '+time(duration)} onChange={n=>{if(ref.current){ref.current.currentTime=n;setAt(n);setEnded(false);}}}/>
    <small>{time(at)} / {time(duration)}</small>
  </div>}
 </div>;
}
