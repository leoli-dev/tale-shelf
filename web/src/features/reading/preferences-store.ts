import {json,message,type Api} from '../library/data.ts';

import type {operations} from '../../api/schema';
export type Preferences=operations['get_preferences']['responses'][200]['content']['application/json'];
const appearance={style:'reading-room',reader_background:'theme',reader_text:'theme'} as const;
export const defaults:Preferences={...appearance,theme:'system',font_family:'serif',font_size:18,line_height:1.8,reader_width:'medium',playback_rate:1};
function parse(v:unknown):Preferences{
 const p=v as Preferences;
 if(!p||!['reading-room','orbit-glass'].includes(p.style)||
    !['theme','white','ivory','yellow','blue','green'].includes(p.reader_background)||
    !['theme','ink','brown','slate'].includes(p.reader_text)||
    !['system','light','dark'].includes(p.theme)||!['serif','sans'].includes(p.font_family)||!['narrow','medium','wide'].includes(p.reader_width)||!Number.isInteger(p.font_size)||p.font_size<14||p.font_size>32||!(p.line_height>=1.4&&p.line_height<=2.4)||!(p.playback_rate>=0.5&&p.playback_rate<=3))throw Error('设置读取失败，请重试。');
 return Object.fromEntries(Object.keys(defaults).map(k=>[k,p[k as keyof Preferences]])) as Preferences;
}
function partial(value:unknown):Partial<Preferences>{
 if(!value||typeof value!=='object'||Array.isArray(value))throw Error('Invalid preference intent');
 const clean=Object.fromEntries(Object.entries(value).filter(([k])=>Object.hasOwn(defaults,k)));
 parse({...defaults,...clean});return clean;
}
// A pre-upgrade journal never observed the installation default. Compare only
// the six values it did observe and never synthesize edits to the new fields.
function journalBase(value:unknown):Partial<Preferences>{
 if(value && typeof value==='object' && Object.keys(appearance).every(k=>!Object.hasOwn(value,k))){
  const parsed=parse({...appearance,...value});
  return Object.fromEntries(Object.entries(parsed).filter(([k])=>!Object.hasOwn(appearance,k)));
 }
 return parse(value);
}
const same=(actual:Preferences,expected:Partial<Preferences>)=>Object.entries(expected).every(([k,v])=>actual[k as keyof Preferences]===v);
function immediateSuccessor(actual:string,base:string){
 return /^"\d+"$/.test(actual)&&/^"\d+"$/.test(base)&&BigInt(actual.slice(1,-1))===BigInt(base.slice(1,-1))+1n;
}
type Recovery={base:Partial<Preferences>;etag:string;attempted:Partial<Preferences>|null;intent:Partial<Preferences>};
type State={prefs:Preferences;persistedPlaybackRate:number|null;loading:boolean;ready:boolean;writable:boolean;busy:boolean;error:string;notice:string};
type Storage=Pick<globalThis.Storage,'getItem'|'setItem'|'removeItem'>;

/** 仅在本标签页记录当前账号的偏好值及写入前提，不包含会话、CSRF 令牌或其他凭据。 */
export class PreferencesStore {
 private state:State={prefs:defaults,persistedPlaybackRate:null,loading:true,ready:false,writable:false,busy:false,error:'',notice:''};
 private listeners=new Set<()=>void>();
 private active=false;
 private generation=0;
 private saved=defaults;
 private etag:string|null=null;
 private pending:Partial<Preferences>={};
 private timer:ReturnType<typeof setTimeout>|undefined;
 private feedback:ReturnType<typeof setTimeout>|undefined;
 private dueAt=0;
 private flight:Promise<void>|null=null;
 private attempt:Recovery|null=null;
 private recovery:Recovery|null=null;
 private recoveredFrom:Recovery|null=null;
 private conflictRefresh=false;
 private leaving=false;
 private api:Api;
 private storage?:Storage;
 private storageKey?:string;
 constructor(api:Api,options?:{actor:string;storage?:Storage}){
  this.api=api;this.storage=options?.storage;
  if(options?.actor)this.storageKey=`taleshelf:preference-intent:${options.actor}`;
 }
 snapshot=()=>this.state;
 subscribe=(fn:()=>void)=>{this.listeners.add(fn);return()=>{this.listeners.delete(fn);};};
 private publish(p:Partial<Omit<State,'writable'>>){if(this.active){this.state={...this.state,...p,writable:this.etag!==null};this.listeners.forEach(fn=>fn());}}
 private journal(){
  if(!this.storage||!this.storageKey)return;
  const uncertain=this.attempt??this.recovery;
  const intent={...uncertain?.intent,...this.pending};
  try{
   if(this.etag&&Object.keys(intent).length){
    const record:Recovery={base:uncertain?.base??this.saved,etag:uncertain?.etag??this.etag,attempted:uncertain?.attempted??null,intent};
    this.storage.setItem(this.storageKey,JSON.stringify(record));
   }else if(!Object.keys(intent).length)this.storage.removeItem(this.storageKey);
  }catch{/* Storage may be unavailable; the live conditional queue still works. */}
 }
 private restored():Recovery|null{
  if(!this.storage||!this.storageKey)return null;
  try{
   const raw=this.storage.getItem(this.storageKey);if(!raw)return null;
   const r=JSON.parse(raw);if(!r||typeof r.etag!=='string'||!/^"\d+"$/.test(r.etag))throw Error('Invalid precondition');
   return {base:journalBase(r.base),etag:r.etag,attempted:r.attempted===null?null:partial(r.attempted),intent:partial(r.intent)};
  }catch{try{this.storage.removeItem(this.storageKey);}catch{}return null;}
 }
 start(){this.active=true;this.leaving=false;this.recovery=this.restored();void this.read().then(()=>this.arm());}
 stop(){this.journal();this.active=false;this.generation++;clearTimeout(this.timer);clearTimeout(this.feedback);this.flight=null;}
 private current(n:number){return this.active&&n===this.generation;}
 private async read(){
  const n=this.generation;this.publish({loading:true,error:''});
  try{
   const r=await this.api.requestWithMeta('/me/preferences',{keepalive:this.leaving});if(!this.current(n))return;
   const p=parse(r.body);if(!r.etag)throw Error('设置读取失败，请重试。');
   if(this.recovery){
    const recovery=this.recovery;
    this.recoveredFrom=null;
    // An ordinary 412 never takes this path. Only an outcome that was unknown
    // (lost response or departed document) is compared with its exact base/result.
    const unchanged=r.etag===recovery.etag&&same(p,recovery.base);
    const committed=recovery.attempted!==null&&immediateSuccessor(r.etag,recovery.etag)&&same(p,{...recovery.base,...recovery.attempted});
    if(unchanged||committed){this.pending={...recovery.intent,...this.pending};this.recoveredFrom=unchanged&&recovery.attempted?{...recovery,intent:this.pending}:null;}
    else{this.pending={};this.publish({notice:'设置已在别处修改，已更新为最新'});}
    this.recovery=null;
   }
   this.saved=p;this.etag=r.etag;this.publish({prefs:{...p,...this.pending},persistedPlaybackRate:p.playback_rate,ready:true,...(this.conflictRefresh?{notice:'设置已在别处修改，已更新为最新'}:{})});this.conflictRefresh=false;this.journal();
  }catch(e){if(this.current(n))this.publish({error:message(e)});}
  finally{if(this.current(n))this.publish({loading:false});}
 }
 private arm(){
  clearTimeout(this.timer);
  if(!this.active||this.state.loading||this.state.error||!Object.keys(this.pending).length)return;
  this.timer=setTimeout(()=>{void this.write(false).catch(()=>{});},Math.max(0,this.dueAt-Date.now()));
 }
 change=(patch:Partial<Preferences>)=>{
  if(!this.active||this.state.loading||!this.state.ready||!this.etag)return;
  this.pending={...this.pending,...patch};this.dueAt=Date.now()+300;clearTimeout(this.feedback);
  this.publish({prefs:{...this.state.prefs,...patch},notice:''});this.journal();this.arm();
 };
 retry=async()=>{
  if(!this.active||this.flight||this.state.loading)return;
  const generation=this.generation;
  this.publish({error:'',notice:''});if(this.recovery||!this.etag)await this.read();if(this.current(generation)&&!this.state.error)await this.flush();
 };
 pagehide=()=>{this.leaving=true;this.journal();clearTimeout(this.timer);void this.flush().catch(()=>{});};
 pageshow=(event?:Event)=>{
  this.leaving=false;
  if(event&&'persisted' in event&&event.persisted===true){
   // A restored document must not resume its old ETag or overwrite a newer
   // document's completed recovery with its pre-departure draft.
   this.generation++;this.flight=null;this.attempt=null;this.recoveredFrom=null;this.pending={};this.recovery=this.restored();this.etag=null;
   clearTimeout(this.timer);clearTimeout(this.feedback);this.publish({busy:false,notice:''});void this.read().then(()=>this.arm());
  }
 };
 savePlaybackRate=async(rate:number)=>{
  if(!this.active||!this.state.ready)return;
  const generation=this.generation;this.change({playback_rate:rate});
  // A normal rate selection changes current playback in the engine, but cannot
  // admit a retry of unrelated failed Settings edits. Keep the default queued.
  if(this.state.error||!this.etag)return false;
  await this.flush();
  return this.current(generation)?!this.state.error&&this.state.prefs.playback_rate===rate:undefined;
 };
 flush=()=>this.write(true);
 private write(force:boolean):Promise<void>{
  const generation=this.generation;
  if(this.flight)return force?this.flight.then(()=>{if(this.current(generation))return this.write(true);}):Promise.resolve();
  if(!this.active||this.state.loading||this.state.error||!this.etag)return Promise.resolve();
  if(this.recovery)return this.read().then(()=>{if(this.current(generation)&&!this.state.error)return this.write(force);});
  if(!force&&Date.now()<this.dueAt){this.arm();return Promise.resolve();}
  clearTimeout(this.timer);
  const patch=Object.fromEntries(Object.entries(this.pending).filter(([k,v])=>v!==this.saved[k as keyof Preferences])) as Partial<Preferences>;
  this.pending={};
  if(!Object.keys(patch).length){this.journal();return Promise.resolve();}
  const n=this.generation,etag=this.etag;
  this.attempt={base:this.saved,etag,attempted:patch,intent:patch};this.journal();this.publish({busy:true,error:'',notice:''});
  const run=async()=>{
   try{
    const r=await this.api.requestWithMeta('/me/preferences',{method:'PATCH',...json(patch),headers:{'Content-Type':'application/json','If-Match':etag},keepalive:this.leaving});
    if(!this.current(n))return;
    const p=parse(r.body);if(!r.etag)throw Error('设置读取失败，请重试。');
    this.attempt=null;this.recoveredFrom=null;this.saved=p;this.etag=r.etag;this.journal();
    const dirty=Object.entries(this.pending).some(([k,v])=>v!==p[k as keyof Preferences]);
    this.publish({prefs:{...p,...this.pending},persistedPlaybackRate:p.playback_rate,notice:dirty?'':'✓ 已保存'});
    clearTimeout(this.feedback);if(!dirty)this.feedback=setTimeout(()=>this.publish({notice:''}),2000);
   }catch(e){
    if(!this.current(n))return;
    clearTimeout(this.timer);
    if(typeof e==='object'&&e!==null&&'status' in e&&e.status===412){
     const origin=this.recoveredFrom;
     this.attempt=null;this.recoveredFrom=null;
     if(origin){this.recovery={...origin,intent:{...origin.intent,...patch,...this.pending}};this.pending={};}
     else{this.recovery=null;this.pending={};this.conflictRefresh=true;}
     this.journal();this.etag=null;await this.read();
     if(!this.current(n))return;
    }else{
     this.recovery={base:this.attempt!.base,etag,attempted:patch,intent:{...patch,...this.pending}};
     this.attempt=null;this.pending={...patch,...this.pending};this.journal();this.publish({error:message(e)});throw e;
    }
   }finally{if(this.current(n)){this.flight=null;this.publish({busy:false});}}
   if(this.current(n)&&!this.state.error&&Object.keys(this.pending).length){if(this.leaving)await this.flush();else this.arm();}
  };
  this.flight=run();return this.flight;
 }
}
