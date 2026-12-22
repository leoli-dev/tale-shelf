import {createContext,useContext,useEffect,useLayoutEffect,useMemo,useRef,useState,useSyncExternalStore,type ReactNode} from 'react';
import {type Api} from '../library/data';
import {usePreferences} from '../reading/PreferencesProvider';
import {PlayerEngine} from './player-engine';
import {PlayerDock} from './PlayerDock';
import {DemoProvider} from '../tts/DemoProvider';
const Context=createContext<PlayerEngine|null>(null);
export function usePlayer(){const p=useContext(Context);if(!p)throw Error('缺少播放器');return p;}
export function useOptionalPlayer(){return useContext(Context);}
export function usePlayerState(){const p=usePlayer();return useSyncExternalStore(p.subscribe,p.snapshot);}
export function PlayerProvider({api,children}:{api:Api;children:ReactNode}){
 const {prefs,persistedPlaybackRate,ready,loading,busy:preferenceBusy,error:preferenceError,retry,savePlaybackRate}=usePreferences();
 const engine=useMemo(()=>{const player=new PlayerEngine(api);player.waitForPreferences(()=>void retry().catch(()=>{}));return player;},[api,retry]),audio=useRef<HTMLAudioElement>(null);
 const [rateError,setRateError]=useState(''),[rateBusy,setRateBusy]=useState(false),scope=useRef<PlayerEngine|null>(engine);scope.current=engine;
 useLayoutEffect(()=>{scope.current=engine;engine.attach(audio.current!);return()=>{scope.current=null;engine.dispose();};},[engine]);
 useEffect(()=>{if(ready)engine.setDefaultRate(prefs.playback_rate);else engine.preferenceReadState(!loading&&preferenceError?'阅读与播放设置未能读取，请重试。':'');},[engine,ready,loading,preferenceError,prefs.playback_rate]);
 useEffect(()=>{if(rateError&&ready&&!loading&&!preferenceBusy&&!preferenceError&&persistedPlaybackRate===prefs.playback_rate)setRateError('');},[engine,rateError,ready,loading,preferenceBusy,preferenceError,persistedPlaybackRate,prefs.playback_rate]);
 async function rate(value:number){if(rateBusy||loading||!ready)return;setRateBusy(true);setRateError('');engine.setRate(value);try{const saved=await savePlaybackRate(value);if(saved===false&&scope.current===engine)setRateError('当前速度已调整，默认速度还没保存。请重试设置。');}catch{if(scope.current===engine)setRateError('播放速度没有保存，请重试。');}finally{if(scope.current===engine)setRateBusy(false);}}
 async function retryRate(){if(rateBusy||loading||!ready)return;setRateBusy(true);try{await retry();}catch{if(scope.current===engine)setRateError('播放速度没有保存，请重试。');}finally{if(scope.current===engine)setRateBusy(false);}}
 return <Context.Provider value={engine}><DemoProvider pauseMain={()=>engine.pause()}>{children}<audio ref={audio} preload="metadata" hidden/><PlayerDock rate={value=>void rate(value)} retryRate={()=>void retryRate()} rateBusy={rateBusy||loading||!ready} rateError={rateError}/></DemoProvider></Context.Provider>;
}
