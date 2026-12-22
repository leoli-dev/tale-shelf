import {useEffect,useState} from 'react';
import type {Api} from '../library/data';
import {message} from '../library/data';
import {referenceVoicesView,type ReferenceVoice} from './data';

/** 每次挂载时加载一次当前账号的私有声音库，修改后重新加载。 */
export function useReferenceVoices(api:Api){
 const [items,setItems]=useState<ReferenceVoice[]|null>(null),[error,setError]=useState(''),[retry,setRetry]=useState(0);
 useEffect(()=>{
  const abort=new AbortController();
  api.request('/reference-voices',{signal:abort.signal})
   .then(value=>{if(!abort.signal.aborted){setItems(referenceVoicesView(value).items);setError('');}})
   .catch(e=>{if(!abort.signal.aborted)setError(message(e));});
  return()=>abort.abort();
 },[api,retry]);
 return {items,error,reload:()=>setRetry(n=>n+1)};
}