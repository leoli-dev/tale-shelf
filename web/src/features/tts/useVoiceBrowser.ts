import {useEffect,useMemo,useRef,useState} from 'react';
import type {Api} from './types';
import {voiceBrowserPage,voiceBrowserQuery,type VoiceScope,type VoiceFilters} from './voice-browser-data';
type Page=ReturnType<typeof voiceBrowserPage>;
type State={key:object;page:Page|null;error:string;more:boolean};
/** 服务端分页和筛选维度可复用于后续的预设选择器。 */
export function useVoiceBrowser(api:Api,scope:VoiceScope,filters:VoiceFilters,generation:number){
 const providerId='providerId'in scope?scope.providerId:undefined,adminModelId='adminModelId'in scope?scope.adminModelId:undefined;
 const {q,language,gender}=filters;
 const key=useMemo(()=>({}),[api,providerId,adminModelId,q,language,gender,generation]),active=useRef(key);active.current=key;
 const facetKey=useMemo(()=>({}),[api,providerId,adminModelId,q,gender,generation]);
 const savedFacets=useRef<{key:object;facets:Page['facets']}|null>(null);
 const [state,setState]=useState<State>({key,page:null,error:'',more:false});
 function read(cursor?:string,signal?:AbortSignal){return api.request(providerId?'/admin/tts/providers/{id}/voices':'/admin/tts/models/{id}/voices',{pathParams:{id:providerId??adminModelId!},query:voiceBrowserQuery({q,language,gender},cursor),signal}).then(value=>voiceBrowserPage(value,!!providerId));}
 useEffect(()=>{const abort=new AbortController();const timer=setTimeout(()=>{void read(undefined,abort.signal).then(page=>{if(!abort.signal.aborted&&active.current===key)setState({key,page,error:'',more:false});}).catch(()=>{if(!abort.signal.aborted&&active.current===key)setState({key,page:null,error:'声音没有加载出来，请重试。',more:false});});},200);return()=>{abort.abort();clearTimeout(timer);};},[key]);
 const visible=state.key===key?state:{key,page:null,error:'',more:false};
 if(visible.page)savedFacets.current={key:facetKey,facets:visible.page.facets};
 const facets=savedFacets.current?.key===facetKey?savedFacets.current.facets:undefined;
 async function loadMore(){if(!visible.page?.cursor||visible.more||active.current!==key)return;const cursor=visible.page.cursor;setState(old=>({...old,more:true}));try{const next=await read(cursor);if(next.cursor===cursor)throw Error();if(active.current===key)setState(old=>old.key===key?{key,page:{...next,items:[...(old.page?.items??[]),...next.items]},error:'',more:false}:old);}catch{if(active.current===key)setState(old=>old.key===key?{...old,error:'声音没有加载出来，请重试。',more:false}:old);}}
 return {...visible,facets,loading:visible.page===null&&!visible.error,loadMore};
}
