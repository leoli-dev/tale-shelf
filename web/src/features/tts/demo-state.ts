import type {DemoClip} from './DemoProvider';

let authorizationRevision=0,demoSequence=0;
export function nextDemoSequence(){return ++demoSequence;}
export function createDemoAuthorization(){
 let current=true;const owners=new Set<()=>void>();
 return {revision:++authorizationRevision,current:()=>current,own(stop:()=>void){if(current)owners.add(stop);else stop();return()=>{owners.delete(stop);};},invalidate(){current=false;for(const stop of owners)stop();owners.clear();}};
}

// Pending snapshots have no server revision. For the same generation they
// cannot undo an accepted terminal state; a different ID starts a new generation.
export function acceptDemoSnapshot(current:DemoClip|null|undefined,next:DemoClip|null|undefined){
 return current?.id===next?.id&&(current?.status==='ready'||current?.status==='failed')&&next?.status==='pending'?current:next;
}

type DemoModel={id:string;enabled:boolean;present:boolean;model_demo?:DemoClip|null};
export function createModelDemoState<M extends DemoModel>(identity:(model:M)=>string){
 let models:M[]=[];
 const authorizations=new Map<string,{identity:string;scope:ReturnType<typeof createDemoAuthorization>}>();
 return {
  get models(){return models;},
  scope(id:string){return authorizations.get(id)?.scope;},
  publish(items:M[]){
   const next=items.map(model=>{
    const previous=models.find(m=>m.id===model.id);
    return previous&&identity(previous)===identity(model)?{...model,model_demo:acceptDemoSnapshot(previous.model_demo,model.model_demo)}:model;
   });
   // Every publication uses the same boundary, before React commits or the
   // next promise continuation can use an obsolete reservation.
   for(const [id,entry] of authorizations){
    const model=next.find(m=>m.id===id),previous=models.find(m=>m.id===id);
    if(!model||identity(model)!==entry.identity||!model.enabled||!model.present||previous?.model_demo?.id!==model.model_demo?.id){entry.scope.invalidate();authorizations.delete(id);}
   }
   for(const model of next)if(!authorizations.has(model.id))authorizations.set(model.id,{identity:identity(model),scope:createDemoAuthorization()});
   models=next;return models;
  },
  dispose(){for(const entry of authorizations.values())entry.scope.invalidate();},
 };
}

// Pending provenance belongs to a clip generation, never just a model/voice control.
export function pendingDemoProvenance(previous:{id:string|null;observed:boolean},id:string|null,pending:boolean,unavailable:boolean,requested=false){
 const observed=previous.id===id&&previous.observed;
 return {id,observed:pending&&(observed||!unavailable||requested)};
}

// Generate has local retry results as well as independently refreshed catalogs.
// Keep their histories separate: repeated old catalogs cannot undo owned work.
export function createDemoGenerationState(initial:DemoClip|null|undefined){
 let catalog=initial??null,value=catalog,revision=0,publication=0,intent=0,observedAt=0;
 type Token={revision:number;id:string|null;issued:number;cancelled?:boolean};
 type Reservation={owner:symbol;token:Token;cancel:()=>void};
 let retry:Reservation|null=null;
 const listeners=new Set<(change:'value'|'retry')=>void>();
 const notify=(change:'value'|'retry')=>{for(const listener of listeners)listener(change);};
 const signature=(clip:DemoClip|null)=>clip?JSON.stringify([clip.id,clip.status,clip.model_id,clip.voice_key,clip.duration_ms,clip.error_message,clip.file_url]):'null';
 const same=(a:DemoClip|null,b:DemoClip|null)=>signature(a)===signature(b);
 function store(next:DemoClip|null){if(same(value,next))return value;value=next;revision++;notify('value');return value;}
 function capture(requested=false):Token{const issued=nextDemoSequence();if(requested)intent=issued;return {revision,id:value?.id??null,issued};}
 function finishRetry(reservation:Reservation){if(retry!==reservation)return;retry=null;notify('retry');}
 return {
  get value(){return value;},
  get retrying(){return retry!==null;},
  subscribe(listener:(change:'value'|'retry')=>void){listeners.add(listener);return()=>{listeners.delete(listener);};},
  capture,
  beginRetry(owner:symbol,cancel:()=>void){if(retry)return null;const reservation={owner,token:capture(true),cancel};retry=reservation;notify('retry');return reservation;},
  finishRetry,
  cancelRetry(reservation:Reservation){reservation.token.cancelled=true;reservation.cancel();finishRetry(reservation);},
  current(token:{revision:number;issued?:number;cancelled?:boolean}){return !token.cancelled&&(!retry||retry.token===token)&&token.revision===revision&&(token.issued??Infinity)>=intent;},
  observe(next:DemoClip|null|undefined,issued=nextDemoSequence()){
   const incoming=next??null;
   // A GET issued before the current request/publication cannot undo it.
   // Future reads can confirm any valid ID; no clip is permanently blacklisted.
   if(issued<Math.max(publication,intent,observedAt))return {changed:false,value};
   observedAt=issued;
   const accepted=acceptDemoSnapshot(catalog,incoming)??null;
   if(same(catalog,accepted))return {changed:false,value};
   catalog=accepted;revision++;
   const nextValue=acceptDemoSnapshot(value,accepted)??null;
   // New authority releases the fence; its existing generation checks still
   // arbitrate a coalesced POST without revoking its legitimate playback intent.
   if(retry&&!same(value,nextValue))finishRetry(retry);
   return {changed:true,value:store(nextValue)};
  },
  publish(token:{revision:number;issued?:number;cancelled?:boolean},next:DemoClip,requested=false){
   if(token.cancelled||retry&&retry.token!==token||(token.issued??Infinity)<intent)return null;
   if(token.revision!==revision){
    if(value?.id!==next.id)return null;
    // The authoritative terminal snapshot wins, including its failure details.
    if(value.status==='failed')return next.status==='failed'?value:null;
    if(value.status==='ready'){if(next.status==='failed')return null;token.revision=revision;if(requested&&(token.issued??Infinity)>=intent)publication=nextDemoSequence();return value;}
   }
   const nextValue=acceptDemoSnapshot(value,next)??null;if(!same(value,nextValue)||requested&&(token.issued??Infinity)>=intent)publication=nextDemoSequence();const accepted=store(nextValue);token.revision=revision;return accepted;
  },
 };
}
