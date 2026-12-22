import {createContext,useCallback,useContext,useEffect,useMemo,useRef,useState,type ReactNode} from 'react';
import {message,type Api} from '../library/data';
import {queueView,installJobCommand,installBatchResult,type Job,type QueueView} from './data';
function deepEqual(a:unknown,b:unknown):boolean{
 if(Object.is(a,b))return true;
 if(typeof a!==typeof b||a===null||b===null||typeof a!=='object')return false;
 if(Array.isArray(a)||Array.isArray(b)){
  if(!Array.isArray(a)||!Array.isArray(b)||a.length!==b.length)return false;
  for(let i=0;i<a.length;i++)if(!deepEqual(a[i],b[i]))return false;
  return true;
 }
 const objA=a as Record<string,unknown>,objB=b as Record<string,unknown>;
 const keysA=Object.keys(objA),keysB=Object.keys(objB);
 if(keysA.length!==keysB.length)return false;
 for(const key of keysA)if(!Object.prototype.hasOwnProperty.call(objB,key)||!deepEqual(objA[key],objB[key]))return false;
 return true;
}
const Context=createContext<{view:QueueView|null;error:string;readVersion:number;readView:QueueView|null;readSerial:()=>number;setJob:(job:Job,submittedRead:number)=>void;setBatchResult:(value:QueueView,id:string,submittedRead:number)=>void;refresh:()=>Promise<QueueView|null>;invalidateOrder:()=>void}>({view:null,error:'',readVersion:0,readView:null,readSerial:()=>0,setJob:()=>{},setBatchResult:()=>{},refresh:async()=>null,invalidateOrder:()=>{}});
const ActiveCountContext=createContext(0);
export function QueueProvider({api,children}:{api:Api;children:ReactNode}){
 const [view,setView]=useState<QueueView|null>(null),[error,setError]=useState(''),[readVersion,setReadVersion]=useState(0),[readView,setReadView]=useState<QueueView|null>(null);const admittedRead=useRef(0),epoch=useRef(0),mounted=useRef(true),latest=useRef(view);latest.current=view;
 const refresh=useCallback(async()=>{const serial=++epoch.current;try{const v=queueView(await api.request('/queue'));if(mounted.current&&serial===epoch.current){const stable=latest.current&&deepEqual(latest.current,v)?latest.current:v;setView(prev=>prev&&deepEqual(prev,stable)?prev:stable);setReadView(prev=>prev&&deepEqual(prev,stable)?prev:stable);setReadVersion(++admittedRead.current);setError(prev=>prev?'':prev);return stable;}}catch(e){if(mounted.current&&serial===epoch.current)setError(message(e));}return null;},[api]);
 const setJob=useCallback((job:Job,submittedRead:number)=>{epoch.current++;const newerRead=admittedRead.current>submittedRead;setView(v=>v?installJobCommand(v,job,newerRead):v);},[]);
 const setBatchResult=useCallback((value:QueueView,id:string,submittedRead:number)=>{epoch.current++;const newerRead=admittedRead.current>submittedRead;setView(v=>v?installBatchResult(v,value,id,newerRead):v);},[]);
 const invalidateOrder=useCallback(()=>{epoch.current++;setView(v=>v?{...v,order_version:''}:v);},[]);
 const readSerial=useCallback(()=>admittedRead.current,[]);
 useEffect(()=>{mounted.current=true;let timer:ReturnType<typeof setTimeout>;let stopped=false;const poll=async()=>{await refresh();if(!stopped)timer=setTimeout(()=>void poll(),latest.current?.active.length?3000:30000);};void poll();return()=>{stopped=true;mounted.current=false;epoch.current++;clearTimeout(timer);};},[refresh]);
 const value=useMemo(()=>({view,error,readVersion,readView,readSerial,setJob,setBatchResult,refresh,invalidateOrder}),[view,error,readVersion,readView,readSerial,setJob,setBatchResult,refresh,invalidateOrder]);
 const activeCount=view?.active.length??0;
 return <ActiveCountContext.Provider value={activeCount}><Context.Provider value={value}>{children}</Context.Provider></ActiveCountContext.Provider>;
}
export function useQueue(){return useContext(Context);}
export function useQueueActiveCount(){return useContext(ActiveCountContext);}
