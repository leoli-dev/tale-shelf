import type {components} from '../../api/schema';
export type Update=components['schemas']['PlaybackUpdate'];
export type ReportReason='tick'|'pause'|'seek'|'switch'|'hidden'|'pagehide'|'ended';
type Checkpoint={value:Update;acknowledged:boolean};
export type ProgressFence={record:Checkpoint|undefined;pending:boolean};
export class ProgressReporter {
 private last=0;
 private timestamp=0;
 private active=true;
 private send:(value:Update,keepalive:boolean)=>Promise<unknown>;
 private now:()=>number;
 private failed:(value:Update)=>void;
 private checkpoints=new Map<string,Checkpoint>();
 constructor(send:(value:Update,keepalive:boolean)=>Promise<unknown>,now=()=>Date.now(),failed:(value:Update)=>void=()=>{}){this.send=send;this.now=now;this.failed=failed;}
 fence(id:string):ProgressFence{const record=this.checkpoints.get(id);return{record,pending:!!record&&!record.acknowledged};}
 local(id:string,fence?:ProgressFence){const record=this.checkpoints.get(id);return record&&(!record.acknowledged||fence?.pending||fence&&record!==fence.record)?record.value:undefined;}
 checkpoint(id:string){return this.checkpoints.get(id)?.value;}
 reconcile(id:string,remote:Update|undefined,_fence:ProgressFence){
  const record=this.checkpoints.get(id);
  if(!record){if(remote)this.checkpoints.set(id,{value:{...remote},acknowledged:true});return remote;}
  if(!remote)return record.value;
  if(remote.client_ts_ms>=record.value.client_ts_ms){
   // The server owns ties, including an equal-timestamp write it rejected.
   this.checkpoints.set(id,{value:{...remote},acknowledged:true});return remote;
  }
  return record.value;
 }
 forget(id:string){this.checkpoints.delete(id);}
 report(value:Omit<Update,'client_ts_ms'>|null,reason:ReportReason){
  if(!this.active||!value)return;
  const now=this.now();if(reason==='tick'&&now-this.last<10000)return;
  this.last=now;this.timestamp=Math.max(now,this.timestamp+1);
  const update={...value,client_ts_ms:this.timestamp},record={value:update,acknowledged:false};
  if(update.client_ts_ms>(this.checkpoints.get(value.rendition_id)?.value.client_ts_ms??-1))this.checkpoints.set(value.rendition_id,record);
  void this.send(update,reason==='hidden'||reason==='pagehide').then(()=>{if(this.active&&this.checkpoints.get(value.rendition_id)===record)record.acknowledged=true;}).catch(()=>{if(this.active&&this.checkpoints.get(value.rendition_id)===record)this.failed(update);});
  return update;
 }
 stop(){this.active=false;this.checkpoints.clear();}
}
