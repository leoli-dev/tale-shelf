import {useEffect,useMemo,useRef,useState} from 'react';
import {json,message,type Api} from '../library/data';
import type {Snapshot} from '../history/snapshot';
import {readingList,type Bookmark} from './data';
import {selectionOffset} from './offset-mapping';
import {focusIntent} from './focus-intent';
import {getViewportRect} from './scroll';

export function bookmarkView(raw:unknown):Bookmark {
 const b=raw as Bookmark;
 readingList<Bookmark>({items:[b],next_cursor:null});
 if(typeof b.id!=='string'||typeof b.note!=='string'||typeof b.excerpt!=='string'||!Number.isSafeInteger(b.revision_number)||!Number.isSafeInteger(b.created_at_ms))throw Error('书签读取失败，请重新读取。');
 return b;
}
export function visibleBookmarkOffset(root:HTMLElement){
 const main=root.closest<HTMLElement>('.section-main')??root,top=getViewportRect(main).top;
 const first=Array.from(root.querySelectorAll<HTMLElement>('p[data-start]')).find(p=>p.getBoundingClientRect().bottom>top);
 return selectionOffset(window.getSelection(),root)??Number(first?.dataset.start??0);
}
type BookmarkOwner={writing:boolean;listeners:Set<(settled:boolean)=>void>};
// Reader routes remount on pathname changes. The pending mutation must outlive
// that view, without becoming visible to another API/account or section.
const owners=new WeakMap<Api,Map<string|undefined,BookmarkOwner>>();
function bookmarkOwner(api:Api,section:string|undefined){
 let sections=owners.get(api);if(!sections){sections=new Map();owners.set(api,sections);}
 let owner=sections.get(section);if(!owner){owner={writing:false,listeners:new Set()};sections.set(section,owner);}return owner;
}
export function useSectionBookmarks(api:Api,snapshot:Snapshot|null,sectionId=snapshot?.section.id){
 const section=sectionId,revision=snapshot?.body.revision_id,currentRevision=snapshot?.section.current_revision.id;
 const owner=bookmarkOwner(api,section);
 const scope=useMemo(()=>({section,revision,currentRevision}),[api,section,revision,currentRevision]);
 // Hide outgoing state during render, before effect cleanup aborts its reads.
 const active=useRef(scope);active.current=scope;
 const [state,setState]=useState<{scope:object;items:Bookmark[];loaded:boolean}>({scope,items:[],loaded:false});
 const [feedback,setFeedback]=useState<{scope:object;error:string;loading:boolean;busy:boolean}>({scope,error:'',loading:false,busy:false});
 const [editor,setEditor]=useState<{scope:object;bookmark:Bookmark;value:string;created:boolean;source:HTMLElement|null}|null>(null);
 const epoch=useRef(0),abort=useRef<AbortController|null>(null),mounted=useRef(false);
 const valid=()=>mounted.current&&active.current===scope;
 function status(value:Partial<typeof feedback>){if(valid())setFeedback(p=>({...p,scope,...value}));}
 async function refresh(clearError=true){
  // Keep mutation ownership through loading, but read only for a loaded revision view.
  if(!section||!revision||!valid())return;
  abort.current?.abort();const controller=new AbortController();abort.current=controller;const token=++epoch.current;status({loading:true,...(clearError?{error:''}:{})});
  try{
   let cursor:string|null=null;const items=new Map<string,Bookmark>(),seen=new Set<string>();
   do{
    const page:{items:Bookmark[];next_cursor:string|null}=readingList<Bookmark>(await api.request('/bookmarks',{query:{section_id:section,order:'position',limit:'100',...(cursor?{cursor}:{})},signal:controller.signal}));
    if(!valid()||controller.signal.aborted||token!==epoch.current)return;
    for(const raw of page.items){const b=bookmarkView(raw);if(b.section_id!==section)throw Error('书签读取失败，请重新读取。');items.set(b.id,b);}
    cursor=page.next_cursor;if(cursor&&seen.has(cursor))throw Error('书签读取失败，请重新读取。');if(cursor)seen.add(cursor);
   }while(cursor);
   setState({scope,items:[...items.values()].sort((a,b)=>a.char_offset-b.char_offset||a.id.localeCompare(b.id)),loaded:true});
  }catch(e){if(valid()&&!controller.signal.aborted&&token===epoch.current)status({error:message(e)});}
  finally{if(valid()&&token===epoch.current)status({loading:false});}
 }
 useEffect(()=>{
  mounted.current=true;setFeedback({scope,error:'',loading:!!section,busy:owner.writing});setEditor(null);
  const reconcile=(settled:boolean)=>{if(!valid())return;epoch.current++;abort.current?.abort();status({busy:owner.writing,loading:false});if(settled)void refresh(false);};
  owner.listeners.add(reconcile);void refresh();
  return()=>{mounted.current=false;owner.listeners.delete(reconcile);epoch.current++;abort.current?.abort();};
 },[scope]);
 async function write(run:()=>Promise<Bookmark|null>,remove?:string){
  if(!valid()||owner.writing)return null;
  // Serialize writes synchronously; a read started before a write can never
  // overwrite its authoritative response. Reconcile even uncertain failures.
  owner.writing=true;owner.listeners.forEach(listener=>listener(false));status({busy:true,error:'',loading:false});
  try{
   const result=await run();if(!valid())return null;
   setState(p=>({scope,loaded:p.scope===scope&&p.loaded,items:(p.scope===scope?p.items:[]).filter(b=>b.id!==(result?.id??remove)).concat(result?[result]:[]).sort((a,b)=>a.char_offset-b.char_offset||a.id.localeCompare(b.id))}));
   return result??true;
  }catch(e){status({error:message(e)});return null;}
  finally{
   owner.writing=false;
   // Mutation admission belongs to API + section, while editors belong to the
   // originating revision view. Invalidate even a new view's pre-commit GET.
   owner.listeners.forEach(listener=>listener(true));
  }
 }
 async function create(offset?:number,source=document.activeElement as HTMLElement|null){
  if(!section||!revision||owner.writing)return;
  const root=document.querySelector<HTMLElement>('.p0-body');if(offset===undefined&&!root)return;
  const intent=focusIntent(source);
  const result=await write(async()=>bookmarkView(await api.request('/bookmarks',{method:'POST',...json({section_id:section,revision_id:revision,char_offset:offset??visibleBookmarkOffset(root!)})})));
  const eligible=intent.eligible();intent.release();
  if(result&&result!==true&&valid()&&eligible)setEditor({scope,bookmark:result,value:result.note,created:true,source});
 }
 async function saveNote(){
  if(!editor||editor.scope!==scope||owner.writing)return;
  const result=await write(async()=>bookmarkView(await api.request('/bookmarks/{id}',{method:'PATCH',pathParams:{id:editor.bookmark.id},...json({note:editor.value})})));
  if(result&&valid())setEditor(null);
 }
 async function remove(id:string){return !!await write(async()=>{await api.request('/bookmarks/{id}',{method:'DELETE',pathParams:{id}});return null;},id);}
 return {items:state.scope===scope?state.items:[],loaded:state.scope===scope&&state.loaded,loading:feedback.scope!==scope?!!section:feedback.loading,error:feedback.scope===scope?feedback.error:'',busy:feedback.scope===scope&&feedback.busy,editor:editor?.scope===scope?editor:null,refresh,create,saveNote,remove,edit:(b:Bookmark,source=document.activeElement as HTMLElement|null)=>setEditor({scope,bookmark:b,value:b.note,created:false,source}),setNote:(value:string)=>setEditor(p=>p?.scope===scope?{...p,value}:p),closeEditor:()=>{if(!owner.writing)setEditor(null);}};
}
export type SectionBookmarkState=ReturnType<typeof useSectionBookmarks>;
