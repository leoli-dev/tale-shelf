import {useEffect,useMemo,useRef,useState} from 'react';
import {parseItems,parseVoice,record,type Api,type Voice} from './types';
function page(value:unknown){const items=parseItems(value,parseVoice);if(!record(value)||(value.next_cursor!==null&&typeof value.next_cursor!=='string'))throw Error();return {items,cursor:value.next_cursor};}
export function useVoiceInventory(api:Api,id:string,generation:number){
 const key=useMemo(()=>({}),[api,id,generation]);const active=useRef(key);active.current=key;
 const [state,setState]=useState<{key:object;rows:Voice[]|null;error:string}>({key,rows:null,error:''});
 useEffect(()=>{let current=true;void(async()=>{let cursor:string|null=null;const rows:Voice[]=[],seen=new Set<string>();do{const next=page(await api.request('/admin/tts/providers/{id}/voices',{pathParams:{id},query:cursor?{cursor}:{}}));rows.push(...next.items);cursor=next.cursor;if(cursor){if(seen.has(cursor))throw Error();seen.add(cursor);}}while(cursor);if(current&&active.current===key)setState({key,rows,error:''});})().catch(()=>{if(current&&active.current===key)setState({key,rows:null,error:'声音数量和默认声音没有加载出来，请重试。'});});return()=>{current=false;};},[api,id,key]);
 return state.key===key?{rows:state.rows,error:state.error,loading:state.rows===null&&!state.error}:{rows:null,error:'',loading:true};
}
export function useVoiceSearch(api:Api,id:string,query:string,generation:number,language=''){
 const key=useMemo(()=>({}),[api,id,query,generation,language]);const active=useRef(key);active.current=key;
 const [state,setState]=useState<{key:object;rows:Voice[]|null;cursor:string|null;error:string;more:boolean}>({key,rows:null,cursor:null,error:'',more:false});
 useEffect(()=>{let current=true;const timer=window.setTimeout(()=>{void api.request('/admin/tts/providers/{id}/voices',{pathParams:{id},query:{...(query?{q:query}:{}),...(language?{language}:{})}}).then(value=>{const next=page(value);if(current&&active.current===key)setState({key,rows:next.items,cursor:next.cursor,error:'',more:false});}).catch(()=>{if(current&&active.current===key)setState({key,rows:null,cursor:null,error:'声音没有加载出来，请重试。',more:false});});},300);return()=>{current=false;window.clearTimeout(timer);};},[api,id,query,key]);
 const visible=state.key===key?state:{key,rows:null,cursor:null,error:'',more:false};
 async function more(){if(!visible.cursor||visible.more||active.current!==key)return;const cursor=visible.cursor;setState(old=>({...old,more:true}));try{const next=page(await api.request('/admin/tts/providers/{id}/voices',{pathParams:{id},query:{...(query?{q:query}:{}),...(language?{language}:{}),cursor}}));if(active.current===key)setState(old=>old.key===key?{key,rows:[...(old.rows??[]),...next.items],cursor:next.cursor,error:'',more:false}:old);}catch{if(active.current===key)setState(old=>old.key===key?{...old,error:'声音没有加载出来，请重试。',more:false}:old);}}
 return {...visible,loading:visible.rows===null&&!visible.error,loadMore:more};
}
