import {useEffect,useState} from 'react';
import {defaultsView,type Defaults} from './audio-data';
import type {Preset} from './presets';
import {initialPreset,presetsView} from './preset-selection';
import {message,type Api} from '../library/data';
import {nextDemoSequence} from './demo-state';

export function usePresetSelection(api:Api,bookId:string,locked:boolean,manual=false){
 const [defaultReady,setDefaultReady]=useState(false);
 const [items,setItems]=useState<Preset[]|null>(null),[choice,choose]=useState<string|null>(null),[defaults,setDefaults]=useState<Defaults|null>(null),[error,setError]=useState(''),[retry,setRetry]=useState(0),[catalogRead,setCatalogRead]=useState(0);
 useEffect(()=>{
  if(manual)return;
  const abort=new AbortController();
  void api.request('/books/{id}/tts-defaults',{pathParams:{id:bookId},signal:abort.signal})
   .then(defaultsView).then(d=>{if(!abort.signal.aborted)setDefaults(d);}).catch(()=>{}).finally(()=>{if(!abort.signal.aborted)setDefaultReady(true);});
  return()=>abort.abort();
 },[api,bookId,manual]);
 useEffect(()=>{
  const abort=new AbortController();let timer:ReturnType<typeof setTimeout>;
  async function read(){
   const readAt=nextDemoSequence();
   try{
    const fresh=presetsView(await api.request('/tts/presets',{signal:abort.signal}));
    if(abort.signal.aborted)return;
    setItems(fresh);setCatalogRead(readAt);setError('');
   }catch(e){if(!abort.signal.aborted)setError(message(e));}
   if(!abort.signal.aborted)timer=setTimeout(()=>void read(),3000);
  }
  if(!locked)void read();
  return()=>{abort.abort();clearTimeout(timer);};
 },[api,bookId,retry,locked]);
 // Once shown, a disappearing preset must never silently become another voice.
 useEffect(()=>{
  if(!manual&&defaultReady&&items&&!locked&&choice===null){
   choose(defaults?.reference_voice_id?'':defaults?.preset_id??initialPreset(items,defaults));
  }
 },[items,choice,defaults,defaultReady,locked,manual]);
 const selected=choice??'';
 const preset=items?.find(p=>p.id===selected),usable=!error&&!!preset&&preset.available&&preset.provider_health==='ok';
 return {items,selected,choose,defaults,preset,usable,error,catalogRead,reload:()=>setRetry(n=>n+1)};
}
