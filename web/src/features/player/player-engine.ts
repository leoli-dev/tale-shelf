import {ApiError} from '../../api/client.ts';
import {book,json,message,type Api,type Book} from '../library/data.ts';
import {audioView,type Rendition,type SectionAudio} from '../tts/audio-data.ts';
import {initialState,nextIndex,resumePosition,sequence,sleepDue,type PlayerState} from './player-store.ts';
import {ProgressReporter,type ReportReason} from './progress-reporter.ts';
import {clearMediaSession,installMediaSession,mediaPosition} from './media-session.ts';
import {progressItems,listeningView,type Progress} from './playback-data.ts';
export type BookEntry={sectionId:string;renditionId:string;resume:boolean};
// Validate a displayed CTA once; subsequent retries retain its resolved rendition.
type BookStart=BookEntry&{verifyEffective?:boolean;cue?:{revisionId:string;startMs:number}};
// Same-session media fault recovery retains the interrupted rendition's live position
// and reporting state, distinct from active resume (which applies a 3-second lead-in).
type MediaRecovery={kind:'recovery';renditionId:string;position:number;explicitSeek:boolean;unreportedSeek:boolean;resumeFloor:number;resumeCompleted:boolean;reportingCheckpoint:Progress|undefined};
// A candidate can fail before the notice is visible. Only a shown version can be confirmed.
type Continuation=MediaRecovery|{kind:'candidate';renditionId:string}|{kind:'shown';renditionId:string;pendingReplayCommit:boolean};
type AdvanceSource={sectionId:string;revisionId:string};
type LoadOptions={recovered:boolean;autoPlay:boolean;entry?:BookStart;continuation?:Continuation;autoAdvanceFrom?:AdvanceSource};
const SUBSTITUTION_NOTICE='当前声音版本已更换，请确认后继续播放。';
// Equal server reads may produce different objects without representing a new checkpoint.
const sameCheckpoint=(a:Progress|undefined,b:Progress|undefined)=>a?.rendition_id===b?.rendition_id&&a?.client_ts_ms===b?.client_ts_ms&&a?.position_ms===b?.position_ms&&a?.duration_ms===b?.duration_ms&&a?.completed===b?.completed;
export class PlayerEngine {
 state=initialState();
 private listeners=new Set<()=>void>();
 private autoAdvanceListeners=new Set<(from:AdvanceSource)=>void>();
 private active=true;
 // A page owns both its in-flight preparation and its unplayed media source.
 // The existing state.ready boolean remains the waiting-next availability flag.
 private preparation:{owner:object;bookId:string;sectionId:string;released:boolean;explicit:boolean;explicitSeek:boolean;revision?:string}|null=null;
 private serial=0;
 private startSerial=0;
 private failedMediaSerial:number|null=null;
 private intent=0;
 private audio:HTMLAudioElement|null=null;
 private timer:ReturnType<typeof setInterval>|null=null;
 private keyboardSeekTimer:ReturnType<typeof setTimeout>|null=null;
 private pendingFastSeek:{target:number}|null=null;
 // The UI may return to the native clock before the outstanding seek settles.
 private get pinnedFastSeek(){return this.fastSeekTimer!==null?this.pendingFastSeek:undefined;}
 private fastSeekTimer:ReturnType<typeof setTimeout>|null=null;
 private clearFastSeek(){if(this.fastSeekTimer)clearTimeout(this.fastSeekTimer);this.fastSeekTimer=null;this.pendingFastSeek=null;}
 private timelineDragging=false;
 setTimelineDragging(active:boolean){this.timelineDragging=active;}
 private cancelKeyboardSeek(){if(this.keyboardSeekTimer)clearTimeout(this.keyboardSeekTimer);this.keyboardSeekTimer=null;}
 private cleanup:(()=>void)[]=[];
 private prefetched:{id:string;value:SectionAudio}|null=null;
 private prefetching:{id:string;serial:number}|null=null;
 private polling:number|null=null;
 private pollAt=0;
 private fading:number|null=null;
 private reporter:ProgressReporter;
 private requestedStart:{bookId:string;sectionId?:string;renditionId?:string;entry?:BookStart}|null=null;
 private reportFailed=false;
 private forgottenRenditions=new Set<string>();
 private forgottenSections=new Set<string>();
 private minimumProgressTs=new Map<string,number>();
 private loadIntent:(LoadOptions&{index:number;renditionId?:string;resolvedId?:string})|null=null;
 private desiredPlaying=false;
 private startAutoPlay=false;
 private resumeFloor=0;
 private resumeCompleted=false;
 // Ready seeks have no local checkpoint until real playback can report them.
 private unreportedSeek=false;
 // Trusted state already accounted for; explicit seeks may override that known state.
 private reportingCheckpoint:Progress|undefined;
 private get pendingSubstitution(){
  const next=this.loadIntent?.continuation;
  return next?.kind==='recovery'?undefined:next;
 }
 private bookCheckpoints=new Map<string,{sectionId:string;renditionId:string;client_ts_ms:number}>();
 private defaultRate=1;
 private bookRates=new Map<string,number>();
 private preferenceGate:Promise<void>|null=null;
 private releasePreferences:(()=>void)|null=null;
 private preferenceError='';
 private retryPreferenceRead:(()=>void)|null=null;
 private api:Api;
 constructor(api:Api){this.api=api;this.reporter=new ProgressReporter((p,keepalive)=>api.request('/playback/progress',{method:'PUT',...json(p),keepalive}),()=>Date.now(),p=>{if(this.state.rendition?.id===p.rendition_id){this.reportFailed=true;this.patch({error:'收听位置没有保存，请检查网络后重试。'});}});}
 get client(){return this.api;}
 // Identifies an actual load attempt, including retries and other entry points.
 get startGeneration(){return this.startSerial;}
 get selectionGeneration(){return this.serial;}
 get mediaFailureGeneration(){return this.failedMediaSerial;}
 get mediaElement(){return this.audio;}
 // Match the section CTA's saved checkpoint while keeping the three-second replay lead-in.
 get resumeDisplayPosition(){return this.preparation&&!this.preparation.explicitSeek&&this.resumeFloor>0?this.resumeFloor/1000:this.state.position;}
 private preparedCheckpoint(progress:Progress|undefined){
  const a=this.audio,p=this.preparation;
  if(!a||!p||p.explicitSeek||this.desiredPlaying||this.state.phase!=='ready'||sameCheckpoint(progress,this.reportingCheckpoint))return;
  this.resumeFloor=progress&&!progress.completed?progress.position_ms:0;
  this.resumeCompleted=false;this.reportingCheckpoint=progress;
  a.currentTime=Math.min(resumePosition(progress),Number.isFinite(a.duration)?Math.max(0,a.duration-0.01):0);
  this.patch({position:a.currentTime});
 }
 async progress(id:string){
  if(!this.active||this.forgottenRenditions.has(id))return undefined;
  const n=this.serial,fence=this.reporter.fence(id),value=await this.api.request('/playback/progress',{query:{rendition_ids:id}});
  if(!this.active||this.forgottenRenditions.has(id))return undefined;
  const remote=progressItems(value,id)[0],known=this.reporter.checkpoint(id),progress=this.reporter.reconcile(id,remote,fence);
  if(this.valid(n)&&this.state.rendition?.id===id&&this.state.phase!=='loading'){
   if(this.preparation)this.preparedCheckpoint(progress);
   else if(!this.unreportedSeek&&remote&&(!known||remote.client_ts_ms>known.client_ts_ms||remote.client_ts_ms===known.client_ts_ms&&(remote.position_ms!==known.position_ms||remote.completed!==known.completed))){this.resumeFloor=remote.position_ms;this.resumeCompleted=remote.completed;}
  }
  if(this.minimumProgressTs.has(id)&&this.minimumProgressTs.get(id)! >(progress?.client_ts_ms??-1))throw Error('收听位置读取失败，请重试。');
  return progress;
 }
 async bookEntry(directory:Book,onResolve?:(entry:BookEntry)=>void,current=()=>this.active):Promise<BookEntry|null>{
  let listening:{section_id:string;rendition_id:string;client_ts_ms:number}|null=null;
  try{listening=listeningView(await this.api.request('/books/{id}/listening',{pathParams:{id:directory.id}}));}catch(e){if(!(e instanceof ApiError&&e.status===404))throw e;}
  if(!current())return null;const local=this.bookCheckpoints.get(directory.id);if(local&&(!listening||local.client_ts_ms>listening.client_ts_ms))listening={section_id:local.sectionId,rendition_id:local.renditionId,client_ts_ms:local.client_ts_ms};else if(listening)this.bookCheckpoints.set(directory.id,{sectionId:listening.section_id,renditionId:listening.rendition_id,client_ts_ms:listening.client_ts_ms});
  if(listening)this.minimumProgressTs.set(listening.rendition_id,Math.max(this.minimumProgressTs.get(listening.rendition_id)??0,listening.client_ts_ms));
  // Only narrow the entry search. Playback still needs every section, including
  // gaps. A newer checkpoint can refer to audio published after the directory.
  const queue=directory.chapters.flatMap(c=>c.sections).filter(s=>
   !this.forgottenSections.has(s.id)&&(s.audio?.rendition_count!==0||s.id===listening?.section_id));
  const at=queue.findIndex(s=>s.id===listening?.section_id);
  const seen=new Map<string,SectionAudio>();
  const effective=async(index:number,resume:boolean)=>{
   if(!current())return null;
   const {id}=queue[index];
   const v=seen.get(id)??audioView(await this.api.request('/sections/{id}/audio',{pathParams:{id}}));
   if(!current())return null;
   seen.set(id,v);
   return v.effective_rendition_id?{sectionId:id,renditionId:v.effective_rendition_id,resume}:null;
  };
  // Completion may redirect to the next section, so a candidate is not yet a final intent.
  if(at>=0&&listening){const candidate=await effective(at,true);if(candidate&&seen.get(listening.section_id)?.items.some(r=>r.id===listening!.rendition_id)){const progress=await this.progress(listening.rendition_id);if(!current())return null;if(!progress?.completed){onResolve?.(candidate);return candidate;}for(let i=at+1;i<queue.length;i++){const next=await effective(i,true);if(next){onResolve?.(next);return next;}}}}
  for(let i=0;i<queue.length;i++){const first=await effective(i,false);if(first){onResolve?.(first);return first;}}return null;
 }
 get startingBook(){return this.state.book?.id??this.requestedStart?.bookId;}
 subscribe=(f:()=>void)=>{this.listeners.add(f);return()=>{this.listeners.delete(f);};};
 onAutoAdvance(f:(from:AdvanceSource)=>void){
  this.autoAdvanceListeners.add(f);
  return ()=>{this.autoAdvanceListeners.delete(f);};
 }
 snapshot=()=>this.state;
 private patch(p:Partial<PlayerState>){if(this.active){this.state={...this.state,...p};for(const f of this.listeners)f();}}
 private valid(n:number){return this.active&&n===this.serial;}
 attach(a:HTMLAudioElement){
  this.audio=a;
  const on=(target:EventTarget,event:string,fn:()=>void)=>{target.addEventListener(event,fn);this.cleanup.push(()=>target.removeEventListener(event,fn));};
  on(a,'timeupdate',()=>{
   if(!this.nativeSource())return;
   if(this.pendingFastSeek&&!this.pinnedFastSeek&&!a.seeking)this.settleFastSeek(a);
   this.patch({position:this.pinnedFastSeek?.target??a.currentTime});this.report('tick');this.prefetch();
  });
  on(a,'play',()=>{if(!this.active||!this.desiredPlaying||this.state.phase==='waiting_next'||this.state.phase==='loading'){a.pause();return;}if(!this.preparation)this.patch({phase:'playing'});this.position();});
  on(a,'pause',()=>{
   // Ignore queued teardown events and preserve play intent for a native media failure.
   if(!this.nativeSource()||!a.paused||a.error)return;
   if(this.desiredPlaying)this.stopPlayIntent();
   if(this.preparation?.released){this.reset();return;}
   if(this.state.phase!=='playing')return;
   this.patch({phase:'paused'});this.report('pause');this.position();
  });
  on(a,'seeked',()=>{
   if(!this.nativeSource()||a.seeking)return;
   this.patch({position:a.currentTime});
   if(this.pendingFastSeek){this.settleFastSeek(a);return;}
   if(this.unreportedSeek&&!this.keyboardSeekTimer)this.report('seek');
   this.position();
  });
  for(const event of ['abort','emptied'])on(a,event,()=>{
   // A teardown notification can arrive while the new source is still seeking.
   if(!this.nativeSource()||this.pendingFastSeek&&a.seeking)return;
   const hadFast=!!this.pendingFastSeek;
   this.clearFastSeek();this.patch({position:a.currentTime});
   if(hadFast)this.updateRecovery(a.currentTime);
   this.position();
  });
  on(a,'ratechange',()=>{if(this.nativeSource())this.position();});
  on(a,'ended',()=>{if(this.canHandleEnded(a))void this.ended();});
  on(a,'error',()=>{
   if(!a.getAttribute('src')||!this.state.rendition||a.dataset.rendition!==this.state.rendition.id||this.state.phase==='ended')return;
   const pendingFastTarget=this.pendingFastSeek?.target;
   const duplicateError=this.failedMediaSerial===this.serial;
   this.failedMediaSerial=this.serial;
   const autoPlay=this.desiredPlaying||this.state.phase==='loading'&&!!this.loadIntent?.autoPlay;
   this.desiredPlaying=false;this.intent++;
   if(this.preparation)this.preparation.explicit=false;
   if(this.preparation?.released){this.reset();return;}
   const intent=this.loadIntent;
   if(intent&&this.nativeSource()){
    const validClock=Number.isFinite(a.currentTime)&&(a.currentTime>0||pendingFastTarget!==undefined||Number.isFinite(a.duration)&&a.duration>0&&a.readyState!==0);
    const livePosition=Math.max(0,validClock?a.currentTime:this.state.position);
    if(!this.pendingSubstitution&&(!duplicateError||pendingFastTarget!==undefined)){
     intent.continuation=this.snapshotRecovery(pendingFastTarget??livePosition);
    }
    this.patch({position:livePosition});
   }
   this.clearFastSeek();
   if(!duplicateError&&intent&&!intent.renditionId&&!intent.recovered)void this.reloadCurrentIntent(true,autoPlay);
   else this.patch({phase:this.preparation?'ready':'paused',error:'音频暂时无法播放，请重试。'});
   this.position();
  });
  on(document,'visibilitychange',()=>{if(document.visibilityState==='hidden')this.report('hidden');this.tick();});
  on(window,'pagehide',()=>this.report('pagehide'));
  const key=(e:KeyboardEvent)=>{if(e.defaultPrevented||e.altKey||e.ctrlKey||e.metaKey||!this.state.rendition||this.preparation)return;const t=e.target as HTMLElement;if(t.closest('input,textarea,select,button,a,summary,[contenteditable="true"],[role="slider"]'))return;if(e.key===' '){e.preventDefault();this.toggle();}else if(e.key==='ArrowLeft'||e.key==='ArrowRight'){e.preventDefault();this.seek(a.currentTime+(e.key==='ArrowLeft'?-15:15),{keyboard:true});}};
  window.addEventListener('keydown',key);this.cleanup.push(()=>window.removeEventListener('keydown',key));
  this.timer=setInterval(()=>this.tick(),250);
 }
 dispose(){this.clearFastSeek();this.cancelKeyboardSeek();this.timelineDragging=false;this.active=false;this.releasePreferences?.();this.releasePreferences=null;this.preferenceGate=null;this.desiredPlaying=false;this.bookCheckpoints.clear();this.minimumProgressTs.clear();this.serial++;this.intent++;this.reporter.stop();this.cleanup.forEach(f=>f());if(this.timer)clearInterval(this.timer);this.audio?.pause();this.audio?.removeAttribute('src');if(this.audio)delete this.audio.dataset.rendition;this.audio?.load();this.audio=null;this.state=initialState();clearMediaSession();}
 forgetRendition(id:string,bookId?:string){this.forgottenRenditions.add(id);this.minimumProgressTs.delete(id);this.reporter.forget(id);if(this.state.phase==='loading'&&(bookId===undefined||bookId===this.startingBook)&&!this.requestedStart?.renditionId&&!this.loadIntent?.resolvedId||this.state.rendition?.id===id||(this.loadIntent?.renditionId===id||this.loadIntent?.resolvedId===id||this.loadIntent?.continuation?.renditionId===id)||this.state.phase==='loading'&&this.requestedStart?.renditionId===id)this.reset();}
 forgetSections(ids:string[],bookId?:string){ids.forEach(id=>this.forgottenSections.add(id));if(this.state.phase==='loading'&&(bookId===undefined||bookId===this.startingBook)&&!this.requestedStart?.sectionId||ids.includes(this.state.queue[this.state.index]?.id)||this.state.phase==='loading'&&!!this.requestedStart?.sectionId&&ids.includes(this.requestedStart.sectionId))this.reset();}
 forgetBook(id:string){const local=this.bookCheckpoints.get(id);if(local)this.reporter.forget(local.renditionId);this.bookCheckpoints.delete(id);if(this.startingBook===id)this.reset();}
 private reset(){this.clearFastSeek();this.cancelKeyboardSeek();this.timelineDragging=false;this.preparation=null;this.serial++;this.intent++;this.desiredPlaying=false;this.requestedStart=null;this.loadIntent=null;this.resumeFloor=0;this.resumeCompleted=false;this.unreportedSeek=false;this.reportingCheckpoint=undefined;this.fading=null;this.prefetched=null;this.reportFailed=false;this.patch({...initialState(),rate:this.state.rate});this.audio?.pause();this.audio?.removeAttribute('src');if(this.audio)delete this.audio.dataset.rendition;this.audio?.load();clearMediaSession();}
 waitForPreferences(retry?:()=>void){if(!this.preferenceGate)this.preferenceGate=new Promise(resolve=>{this.releasePreferences=resolve;});this.retryPreferenceRead=retry??null;}
 preferenceReadState(error:string){if(!this.preferenceGate)return;this.preferenceError=error;if(this.requestedStart)this.patch({phase:error?'paused':'loading',error});}
 setDefaultRate(rate:number){if(!Number.isFinite(rate)||rate<0.5||rate>3)return;this.defaultRate=rate;this.preferenceError='';if(!this.startingBook){if(this.audio)this.audio.playbackRate=rate;this.patch({rate});}this.preferenceGate=null;this.releasePreferences?.();this.releasePreferences=null;}
 setRate(rate:number){if(!Number.isFinite(rate)||rate<0.5||rate>3)return;const book=this.startingBook;if(book)this.bookRates.set(book,rate);if(this.audio)this.audio.playbackRate=rate;this.patch({rate});this.position();}
 private nativeSource(){return this.active&&!!this.state.rendition&&this.audio?.dataset.rendition===this.state.rendition.id&&!!this.audio?.getAttribute('src')&&!['idle','loading','waiting_next'].includes(this.state.phase);}
 private canHandleEnded(a:HTMLAudioElement){
  if(!this.nativeSource()||this.preparation||this.pendingSubstitution||this.state.phase==='ended'||this.failedMediaSerial===this.serial)return false;
  if(this.pinnedFastSeek||this.pendingFastSeek&&a.seeking)return false;
  if(!Number.isFinite(a.duration)||a.duration<=0)return false;
  if(a.ended)return true;
  if(this.loadIntent?.continuation)return false;
  return Number.isFinite(a.currentTime)&&a.currentTime>0&&a.duration-a.currentTime<=Math.min(0.5,a.duration*0.05);
 }
 private snapshotRecovery(position:number,fromSeek=false):MediaRecovery{
  const prior=this.loadIntent?.continuation;
  const pendingSeek=!!this.pendingFastSeek;
  const explicitSeek=fromSeek||pendingSeek||!!this.preparation?.explicitSeek||prior?.kind==='recovery'&&prior.explicitSeek;
  return {
   kind:'recovery',renditionId:this.state.rendition!.id,position:Math.max(0,position),
   explicitSeek,unreportedSeek:pendingSeek||this.unreportedSeek,
   resumeFloor:pendingSeek?0:this.resumeFloor,resumeCompleted:!pendingSeek&&this.resumeCompleted,
   reportingCheckpoint:this.reportingCheckpoint
  };
 }
 private resolveTargetRendition(v:SectionAudio,renditionId?:string,next?:Continuation){
  // A paused default can follow a new selection, but the replacement still needs a notice.
  const keep=next&&(next.kind!=='recovery'||next.explicitSeek||this.loadIntent?.autoPlay)&&
   !this.forgottenRenditions.has(next.renditionId)&&v.items.some(item=>item.id===next.renditionId);
  const target=renditionId??(keep?next.renditionId:v.effective_rendition_id);
  return v.items.find(item=>item.id===target);
 }
 private reloadCurrentIntent(recovered=false,autoPlay=true){
  const intent=this.loadIntent;
  return this.load(this.state.index,intent?.renditionId,{recovered,autoPlay,entry:intent?.entry,continuation:intent?.continuation,
   autoAdvanceFrom:recovered&&autoPlay?intent?.autoAdvanceFrom:undefined});
 }
 private position(){if(!this.preparation&&this.nativeSource())mediaPosition(this.pinnedFastSeek?.target??this.audio!.currentTime,this.audio!.duration,this.audio!.playbackRate,this.state.phase==='playing');}
 private settleFastSeek(a:HTMLAudioElement){
  this.clearFastSeek();
  // Interim clock reports after the UI timeout must not fence a deliberate rewind.
  this.unreportedSeek=true;this.resumeFloor=0;this.resumeCompleted=false;
  this.report('seek');this.updateRecovery(a.currentTime);this.position();
 }
 private updateRecovery(position:number){
  const intent=this.loadIntent;
  if(intent?.continuation?.kind!=='recovery'||intent.continuation.renditionId!==this.state.rendition?.id||!Number.isFinite(position))return;
  intent.continuation=this.snapshotRecovery(position,true);
 }
 // Reconcile at the write boundary even for reads from older UI intents. Never seek here.
 report(reason:ReportReason){
  if(this.pinnedFastSeek)return;
  if(reason==='tick'&&(this.timelineDragging||this.keyboardSeekTimer))return;
  if(reason!=='tick')this.cancelKeyboardSeek();
  const a=this.audio,r=this.state.rendition;
  if(this.pendingSubstitution||this.preparation||this.state.phase==='ready'||!a||!r||!Number.isFinite(a.duration)||a.duration<=0||this.state.phase==='loading'||this.state.phase==='waiting_next')return;
  const trusted=this.reporter.checkpoint(r.id);
  if(trusted&&!sameCheckpoint(trusted,this.reportingCheckpoint)){
   this.reportingCheckpoint=trusted;if(!this.unreportedSeek){this.resumeFloor=trusted.position_ms;this.resumeCompleted=trusted.completed;}
  }
  const completed=reason==='ended'||a.ended||this.resumeCompleted,duration_ms=Math.round(a.duration*1000);
  // Native terminal pause, ended and final advance share one completed checkpoint.
  // A deliberate seek or explicit retry still owns a new write.
  if((a.ended||reason==='ended')&&completed&&!this.unreportedSeek&&reason!=='seek'&&trusted?.completed&&trusted.position_ms===duration_ms&&trusted.duration_ms===duration_ms)return;
  const update=this.reporter.report({rendition_id:r.id,position_ms:completed?duration_ms:Math.min(duration_ms,Math.max(this.resumeFloor,Math.round(a.currentTime*1000))),duration_ms,completed},reason);
  if(update){
   this.unreportedSeek=false;this.reportingCheckpoint=this.reporter.checkpoint(r.id);this.resumeFloor=update.position_ms;this.resumeCompleted=update.completed;
  }
  const track=this.state.queue[this.state.index];
  if(update&&this.state.book&&track&&update.client_ts_ms>(this.bookCheckpoints.get(this.state.book.id)?.client_ts_ms??-1))this.bookCheckpoints.set(this.state.book.id,{sectionId:track.id,renditionId:r.id,client_ts_ms:update.client_ts_ms});
 }
 prepare(bookId:string,sectionId:string,owner:object={},revision?:string){
  if(!this.active)return Promise.resolve();
  if(this.preparation?.owner===owner)return Promise.resolve();
  if(this.state.phase==='ready'&&!this.desiredPlaying&&!this.preparation?.explicit&&this.preparation?.bookId===bookId&&this.preparation.sectionId===sectionId&&(!revision||this.preparation.revision===revision)){this.preparation={owner,bookId,sectionId,released:false,explicit:false,explicitSeek:false,revision};return Promise.resolve();}
  if(this.state.phase!=='idle')return Promise.resolve();
  return this.start(bookId,sectionId,undefined,undefined,owner,revision);
 }
 releasePreparation(owner:object){
  const p=this.preparation;if(p?.owner!==owner)return;
  p.released=true;
  // An explicit gesture owns an unresolved play attempt across route cleanup.
  if(!this.desiredPlaying&&!p.explicit)this.reset();
 }
 startBookEntry(bookId:string,entry:BookEntry){return this.start(bookId,entry.sectionId,entry.renditionId,{...entry,verifyEffective:true});}
 startFromCue(bookId:string,sectionId:string,rendition:Rendition,startMs:number){
  if(!Number.isFinite(startMs)||startMs<0)return;
  return this.start(bookId,sectionId,rendition.id,{
   sectionId,renditionId:rendition.id,resume:false,verifyEffective:true,
   cue:{revisionId:rendition.revision_id,startMs}
  });
 }
 async start(bookId:string,sectionId?:string,renditionId?:string,entry?:BookStart,prepareOwner?:object,preparedRevision?:string){
  if(!prepareOwner&&!entry&&this.state.phase==='ready'&&this.state.book?.id===bookId&&this.state.queue[this.state.index]?.id===sectionId&&(!renditionId||renditionId===this.state.rendition?.id)){await this.play();return;}
  if(this.active){const prior=this.startingBook;if(prior&&!this.preferenceGate)this.bookRates.set(prior,this.state.rate);}
  if(!this.active)return;this.startSerial++;this.report('switch');this.clearFastSeek();this.preparation=prepareOwner?{owner:prepareOwner,bookId,sectionId:sectionId!,released:false,explicit:false,explicitSeek:false,revision:preparedRevision}:null;this.requestedStart={bookId,sectionId,renditionId,entry};this.reportFailed=false;this.loadIntent=null;this.desiredPlaying=false;this.startAutoPlay=!prepareOwner;const n=++this.serial;this.intent++;this.audio?.pause();this.audio?.removeAttribute('src');clearMediaSession();this.patch({phase:'loading',sleep:null,book:null,queue:[],index:-1,error:'',rendition:null,waiting:null,ready:false,checking:false});
  try{
   if(this.preferenceGate){if(this.preferenceError)this.patch({phase:'paused',error:this.preferenceError});await this.preferenceGate;if(!this.valid(n))return;this.patch({phase:'loading',error:''});}
   this.patch({rate:this.bookRates.get(bookId)??this.defaultRate});
   const b=book(await this.api.request('/books/{id}',{pathParams:{id:bookId}}));if(!this.valid(n))return;if(b.id!==bookId)throw Error('目录读取失败，请重新加载。');
   if(!sectionId){entry=await this.bookEntry(b,entry=>{if(this.valid(n))this.requestedStart={bookId,sectionId:entry.sectionId,renditionId:entry.renditionId,entry};},()=>this.valid(n))??undefined;if(!this.valid(n))return;if(!entry)throw Error('这本书还没有可以收听的节。');sectionId=entry.sectionId;renditionId=entry.renditionId;}
   if(!this.valid(n))return;const queue=sequence(b).filter(s=>!this.forgottenSections.has(s.id)),index=sectionId?queue.findIndex(s=>s.id===sectionId):0;if(index<0||!queue[index])throw Error('这本书还没有可以收听的节。');
   this.patch({book:b,queue,index,sleep:null});this.prefetched=null;await this.load(index,renditionId,{autoPlay:this.startAutoPlay,entry});
  }catch(e){if(this.valid(n)){if(this.preparation)this.preparation.explicit=false;if(this.preparation?.released)this.reset();else this.patch({phase:'paused',error:message(e)});}}
 }
 async load(index:number,renditionId?:string,{recovered=false,autoPlay=true,entry,continuation:next,autoAdvanceFrom}:Partial<LoadOptions>={}){
  if(!this.active||!this.audio)return;
  const track=this.state.queue[index],leavingPreparation=!!(this.preparation&&track&&track.id!==this.preparation.sectionId);
  if(this.preparation&&autoPlay)this.preparation.explicit=true;
  // Account for the old source while its never-played reporting guard still owns it.
  // Fault recovery and substitution confirmation reload in place rather than switching tracks.
  if(!next)this.report('switch');
  this.clearFastSeek();this.cancelKeyboardSeek();this.loadIntent={index,renditionId,recovered,autoPlay,entry,continuation:next,autoAdvanceFrom};this.reportFailed=false;this.desiredPlaying=false;this.resumeFloor=0;this.resumeCompleted=false;this.unreportedSeek=false;this.reportingCheckpoint=undefined;const n=++this.serial;this.intent++;const a=this.audio;
  const keepEndSleep=next?.kind==='recovery'&&this.state.sleep?.kind==='end'&&this.state.sleep.rendition===next.renditionId;
  const loading:Partial<PlayerState>={index,sleep:this.state.sleep?.kind==='end'&&!keepEndSleep?null:this.state.sleep,phase:'loading',error:'',rendition:null,versions:[],waiting:null,ready:false,checking:false,position:0,duration:0};
  // Publish loading before pausing/clearing the outgoing element so teardown
  // events (pause/emptied/abort) cannot emit spurious reports or state flashes.
  if(leavingPreparation)this.preparation=null;
  this.patch(loading);
  a.pause();a.removeAttribute('src');delete a.dataset.rendition;a.load();clearMediaSession();this.fading=null;a.volume=1;
  if(!track){this.patch({phase:'ended'});return;}
  try{
   // Prefetch warms the endpoint; the handoff always validates its mutable selection.
   const v=audioView(await this.api.request('/sections/{id}/audio',{pathParams:{id:track.id}}));if(!this.valid(n))return;this.prefetched=null;if(v.section_id!==track.id)throw Error('音频版本没有加载出来，请重试。');
   if(this.preparation?.revision&&v.current_revision_id!==this.preparation.revision){this.reset();return;}
   if(entry?.verifyEffective&&v.effective_rendition_id!==entry.renditionId)throw Error('收听入口已更新，请重新选择。');
   const r=this.resolveTargetRendition(v,renditionId,next);
   if(!r){this.loadIntent.continuation=undefined;if(this.preparation){this.reset();return;}const clearEnd=this.state.sleep?.kind==='end'?{sleep:null}:{};if(renditionId){this.patch({phase:'paused',versions:v.items,error:'这个声音版本已被删除，请重新选择。',...clearEnd});return;}this.patch({phase:'waiting_next',waiting:v,versions:v.items,...clearEnd});this.pollAt=Date.now();return;}
   if(this.forgottenRenditions.has(r.id))throw Error('这个声音版本已被删除，请重新选择。');
   if(entry?.cue&&(v.current_revision_id!==entry.cue.revisionId||r.revision_id!==entry.cue.revisionId||!r.is_current_revision))throw Error('正文版本已更新，请重新选择播放位置。');
   const intent=this.loadIntent;
   if(next&&next.renditionId!==r.id)intent.continuation={kind:'candidate',renditionId:r.id};
   if(intent.continuation?.kind==='candidate'){
    intent.autoPlay=false;
    if(this.preparation)this.preparation.explicit=false;
    if(this.preparation?.released){this.reset();return;}
   }
   const recovery=intent.continuation?.kind==='recovery'?intent.continuation:undefined;
   const unconfirmed=!!this.pendingSubstitution;
   intent.resolvedId=r.id;
   if(entry)intent.entry={...entry,verifyEffective:false};
   const fence=this.reporter.fence(r.id);
   let result:{items:Progress[]};
   try{
    result=await this.api.request('/playback/progress',{query:{rendition_ids:r.id}}) as {items:Progress[]};
   }catch(e){
    if(this.valid(n)&&!renditionId&&!recovered&&e instanceof ApiError&&e.status===404){
     await this.reloadCurrentIntent(true,intent.autoPlay);return;
    }
    throw e;
   }
   if(!this.valid(n))return;
   const items=progressItems(result,r.id);
   a.dataset.rendition=r.id;this.patch({rendition:r,versions:v.items,...(this.state.sleep?.kind==='end'&&this.state.sleep.rendition!==r.id?{sleep:null}:{})});const progress=this.reporter.reconcile(r.id,items[0],fence);if(this.minimumProgressTs.has(r.id)&&this.minimumProgressTs.get(r.id)! >(progress?.client_ts_ms??-1))throw Error('收听位置读取失败，请重试。');
   // Apply an explicit paragraph start before play, with no resume lead-in or saved progress floor.
   // Keep fault recovery / unconfirmed substitution context until playback succeeds or an explicit switch occurs.
   const metadata=()=>{
    if(!this.valid(n)||this.failedMediaSerial===n)return;
    const latest=this.reporter.checkpoint(r.id)??progress;
    const maxTime=Number.isFinite(a.duration)?Math.max(0,a.duration-0.01):0;
    this.reportingCheckpoint=latest;
    if(recovery){
     if(this.preparation)this.preparation.explicitSeek=recovery.explicitSeek;
     this.unreportedSeek=recovery.unreportedSeek;
     const previous=recovery.reportingCheckpoint;
     const newerPeer=latest&&!sameCheckpoint(latest,previous)&&(!previous||latest.client_ts_ms>previous.client_ts_ms||
      latest.client_ts_ms===previous.client_ts_ms&&(latest.position_ms!==previous.position_ms||latest.completed!==previous.completed));
     this.resumeFloor=recovery.unreportedSeek?0:newerPeer&&!latest.completed?latest.position_ms:recovery.resumeFloor;
     this.resumeCompleted=recovery.unreportedSeek?false:newerPeer?latest.completed:recovery.resumeCompleted;
     a.currentTime=Math.min(recovery.position,maxTime);
    }else{
     const fresh=entry?.resume===false;
     this.resumeFloor=!fresh&&latest&&!latest.completed?latest.position_ms:0;
     this.resumeCompleted=false;
     if(!unconfirmed&&intent.entry)intent.entry={...intent.entry,resume:true,cue:undefined};
     a.currentTime=Math.min(fresh?(entry.cue?.startMs??0)/1000:resumePosition(latest),maxTime);
    }
    a.playbackRate=this.state.rate;
    const replay=entry?.resume===false||!!latest?.completed;
    if(unconfirmed)intent.continuation={kind:'shown',renditionId:r.id,pendingReplayCommit:replay};
    this.patch({
     duration:Number.isFinite(a.duration)?a.duration:0,position:a.currentTime,phase:this.preparation?'ready':'paused',
     ...(unconfirmed&&!intent.autoPlay?{error:SUBSTITUTION_NOTICE}:{})
    });
    if(!recovery&&!unconfirmed&&replay)this.report('seek');
    if(!this.preparation){this.installSession(n);this.position();}
    if(intent.autoPlay)void this.play(intent.autoAdvanceFrom);
   };
   a.addEventListener('loadedmetadata',metadata,{once:true});this.cleanup.push(()=>a.removeEventListener('loadedmetadata',metadata));a.src=r.file_url;a.load();
  }catch(e){if(this.valid(n)){if(this.preparation)this.preparation.explicit=false;if(this.preparation?.released)this.reset();else this.patch({phase:'paused',error:message(e)});}}
 }
 private installSession(n:number){
  const b=this.state.book,track=this.state.queue[this.state.index],a=this.audio;if(!b||!track||!a)return;
  installMediaSession(track.title,b.title,b.cover_url,{play:()=>{if(this.valid(n))void this.play();},pause:()=>{if(this.valid(n))this.pause();},seek:(v,fast)=>{if(this.valid(n))this.seek(v,{fast});},back:()=>{if(this.valid(n))this.seek(a.currentTime-15);},forward:()=>{if(this.valid(n))this.seek(a.currentTime+15);},previous:()=>{if(this.valid(n))void this.advance(-1);},next:()=>{if(this.valid(n))void this.advance();}});
 }
 async play(autoAdvanceFrom?:AdvanceSource){
  const a=this.audio;
  if(!a||!this.active||!this.state.rendition||this.state.phase==='loading'||this.state.phase==='waiting_next'||this.expireSleep())return;
  if(this.failedMediaSerial===this.serial||this.pendingSubstitution?.kind==='candidate'){
   await this.reloadCurrentIntent();return;
  }
  if(this.preparation)this.preparedCheckpoint(this.reporter.checkpoint(this.state.rendition.id));
  if(!this.pendingSubstitution&&a.ended)this.seek(0);
  const n=this.serial,i=++this.intent;
  this.desiredPlaying=true;
  if(this.loadIntent)this.loadIntent.autoPlay=true;
  this.fading=null;a.volume=1;
  try{
   await a.play();
   if(!this.valid(n))return;
   if(i!==this.intent){if(!this.desiredPlaying)a.pause();return;}
   const shown=this.pendingSubstitution;
   const commitReplay=shown?.kind==='shown'&&shown.pendingReplayCommit;
   if(this.loadIntent){
    if(shown&&this.loadIntent.entry)this.loadIntent.entry={...this.loadIntent.entry,resume:true};
    this.loadIntent.continuation=undefined;
    this.loadIntent.autoAdvanceFrom=undefined;
   }
   if(this.preparation?.explicitSeek){
    this.resumeFloor=0;this.resumeCompleted=false;
    this.reportingCheckpoint=this.reporter.checkpoint(this.state.rendition.id);
   }
   this.preparation=null;
   this.patch({phase:'playing',error:''});
   if(commitReplay)this.report('seek');
   this.installSession(n);this.position();
  }catch{
   if(!this.valid(n)||i!==this.intent)return;
   this.desiredPlaying=false;
   if(this.preparation)this.preparation.explicit=false;
   if(this.preparation?.released)this.reset();
   else this.patch({phase:this.preparation?'ready':'paused',error:'音频暂时无法播放，请点击播放重试。'});
   return;
  }
  // A native play event can precede a rejected play promise. Notify the reader
  // only once the next source has started and the play intent is still current.
  if(autoAdvanceFrom)for(const listener of this.autoAdvanceListeners)listener(autoAdvanceFrom);
 }
 private stopPlayIntent(){
  if(this.preparation)this.preparation.explicit=false;
  this.startAutoPlay=false;
  if(this.loadIntent)this.loadIntent.autoPlay=false;
  this.desiredPlaying=false;this.intent++;
 }
 pause(){this.stopPlayIntent();this.audio?.pause();this.report('pause');if(this.preparation?.released)this.reset();}
 retry(){if(this.preferenceGate&&this.preferenceError){this.preferenceError='';this.patch({phase:'loading',error:''});this.retryPreferenceRead?.();}else if(this.reportFailed){this.reportFailed=false;this.patch({error:''});this.report('seek');}else if(this.state.book)void this.reloadCurrentIntent();else if(this.requestedStart){const r=this.requestedStart;void this.start(r.bookId,r.sectionId,r.renditionId,r.entry);}}
 toggle(){if(this.preferenceGate&&this.preferenceError)this.retry();else if(this.state.phase==='playing')this.pause();else if(this.state.phase==='waiting_next')void this.recheck(true);else if(this.state.rendition)void this.play();else if(this.state.book)void this.reloadCurrentIntent();}
 seek(value:number,options:{keyboard?:boolean;fast?:boolean}={}){
  const a=this.audio;if(!a||!this.nativeSource()||!Number.isFinite(value)||!Number.isFinite(a.duration)||a.duration<=0)return;
  if(this.pendingSubstitution?.kind==='candidate')return;
  const confirmedSubstitution=this.pendingSubstitution?.kind==='shown';
  const clearNotice=confirmedSubstitution&&this.state.error===SUBSTITUTION_NOTICE?{error:''}:{};
  if(this.preparation)this.preparation.explicitSeek=true;
  this.unreportedSeek=true;this.resumeFloor=0;this.resumeCompleted=false;this.reportingCheckpoint=this.reporter.checkpoint(this.state.rendition!.id);this.cancelKeyboardSeek();
  const target=Math.min(a.duration,Math.max(0,value));this.clearFastSeek();
  if(confirmedSubstitution&&this.loadIntent){
   this.loadIntent.continuation=this.snapshotRecovery(target,true);
   if(this.loadIntent.entry)this.loadIntent.entry={...this.loadIntent.entry,resume:true};
  }
  if(options.fast&&typeof a.fastSeek==='function'){
   const n=this.serial;this.pendingFastSeek={target};
   this.fastSeekTimer=setTimeout(()=>{
    if(!this.valid(n)||!this.nativeSource())return;
    this.fastSeekTimer=null;
    this.patch({position:a.currentTime});
    if(a.seeking)this.position();else this.settleFastSeek(a);
   },1500);
   try{a.fastSeek(target);}catch{this.clearFastSeek();a.currentTime=target;this.patch({position:a.currentTime,...clearNotice});this.report('seek');}
   // Stop pinning the display after a bounded wait. A still-seeking native clock
   // owes its explicit checkpoint at seeked; ordinary clock reports may resume.
   const nextPosition=this.pendingFastSeek?target:a.currentTime;
   this.updateRecovery(nextPosition);
   this.patch({position:nextPosition,...clearNotice});this.position();return;
  }
  a.currentTime=target;this.patch({position:a.currentTime,...clearNotice});this.position();
  if(options.keyboard){const n=this.serial;this.keyboardSeekTimer=setTimeout(()=>{this.keyboardSeekTimer=null;if(this.valid(n)){this.report('seek');this.updateRecovery(a.currentTime);}},300);}else this.report('seek');
  this.updateRecovery(a.currentTime);
 }

 async advance(delta=1,autoAdvanceFrom?:AdvanceSource){
  const index=nextIndex(this.state,delta);
  if(index<0){this.pause();this.patch({phase:'ended'});this.position();return;}
  await this.load(index,undefined,{autoAdvanceFrom});
 }
 private async ended(){
  if(this.preparation)return;
  this.report('ended');
  const {sleep,rendition,queue,index}=this.state;
  if(sleepDue(sleep,Date.now(),rendition?.id??'',true)){this.stopPlayIntent();this.fading=null;this.patch({sleep:null,phase:'paused'});if(this.audio){this.audio.pause();this.audio.volume=1;}this.position();return;}
  await this.advance(1,rendition&&queue[index]?{sectionId:queue[index].id,revisionId:rendition.revision_id}:undefined);
 }
 private prefetch(){if(this.preparation)return;const s=this.state;if(s.phase==='loading'||!Number.isFinite(s.duration)||s.duration<=0)return;const next=s.queue[s.index+1];if(!next||s.duration-s.position>30||this.prefetched?.id===next.id||this.prefetching?.id===next.id&&this.prefetching.serial===this.serial)return;const n=this.serial,request={id:next.id,serial:n};this.prefetching=request;void this.api.request('/sections/{id}/audio',{pathParams:{id:next.id}}).then(audioView).then(value=>{if(this.valid(n))this.prefetched={id:next.id,value};}).catch(()=>{}).finally(()=>{if(this.prefetching===request)this.prefetching=null;});}
 async recheck(play=false){if(this.polling===this.serial||!this.active||this.state.phase!=='waiting_next')return;const n=this.serial,track=this.state.queue[this.state.index];if(!track)return;this.polling=n;this.patch({checking:true});try{const v=audioView(await this.api.request('/sections/{id}/audio',{pathParams:{id:track.id}}));if(!this.valid(n))return;this.patch({waiting:v,ready:!!v.effective_rendition_id,error:''});if(play&&v.effective_rendition_id){this.prefetched={id:track.id,value:v};await this.load(this.state.index);}}catch(e){if(this.valid(n))this.patch({error:message(e)});}finally{if(this.polling===n)this.polling=null;if(this.valid(n))this.patch({checking:false});}}
 setSleep(value:string){if(value==='end'&&!this.state.rendition||!['off','end','15','30','45','60'].includes(value))return;this.fading=null;if(this.audio)this.audio.volume=1;this.patch({sleep:value==='off'?null:value==='end'&&this.state.rendition?{kind:'end',rendition:this.state.rendition.id}:{kind:'minutes',minutes:Number(value),deadline:Date.now()+Number(value)*60000}});}
 private expireSleep(){const s=this.state.sleep;if(s?.kind==='minutes'&&Date.now()>=s.deadline){if(this.fading===null)this.fading=Date.now();return true;}return false;}
 private tick(){if(!this.active)return;const a=this.audio,s=this.state.sleep;this.expireSleep();if(a&&s?.kind==='end'&&s.rendition===this.state.rendition?.id&&this.state.phase==='playing'){const remaining=(a.duration-a.currentTime)/a.playbackRate;a.volume=Math.min(1,Math.max(0,remaining/5));}if(a&&this.fading!==null){a.volume=Math.max(0,1-(Date.now()-this.fading)/5000);if(a.volume===0){this.pause();a.volume=1;this.fading=null;this.patch({sleep:null,error:'定时已结束，播放已暂停。'});}}if(this.state.phase==='waiting_next'&&this.state.waiting?.active_jobs.some(j=>['queued','running','retry_wait'].includes(j.status))&&Date.now()-this.pollAt>=10000){this.pollAt=Date.now();void this.recheck();}}
}
