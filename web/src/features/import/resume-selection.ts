import { folderPlan,hashFiles } from './folder-plan.ts';
import { resumeMatches,type Admission,type UploadRunner } from './upload-runner.ts';
import type { Api,ImportDetail } from './types.ts';
export class ResumeSelection {
 private serial=0;private active=true;private scope:Admission|undefined;
 matches=new Map<number,File>();mismatches:ReturnType<typeof resumeMatches>['mismatches']=[];extra:string[]=[];busy=false;confirmed=false;
 private runner:UploadRunner;constructor(runner:UploadRunner){this.runner=runner;}
 cancel(){this.serial++;this.active=false;this.matches.clear();this.mismatches=[];this.extra=[];this.busy=false;this.confirmed=false;}
 async prepare(value:ImportDetail,files:File[],api:Api,hash=hashFiles){
  const serial=++this.serial;this.scope=this.runner.scope(api);const scope=this.scope;
  this.matches.clear();this.mismatches=[];this.extra=[];this.confirmed=false;this.busy=true;
  const current=()=>this.active&&serial===this.serial&&this.runner.valid(scope);
  try{const plan=await hash(folderPlan(files),current);if(!current())return false;const result=resumeMatches(value,plan);this.matches=result.matches;this.mismatches=result.mismatches;this.extra=result.extra.map(f=>f.rel_path);this.confirmed=!this.mismatches.length&&!this.extra.length;this.busy=false;if(this.confirmed)this.send(value);return true;}
  catch(error){if(current()){this.busy=false;throw error;}return false;}
 }
 get awaitingConfirmation(){return !this.confirmed&&(this.mismatches.length>0||this.extra.length>0);}
 canSend(idx?:number){return this.active&&!this.busy&&this.confirmed&&this.runner.valid(this.scope)&&(idx===undefined?this.matches.size>0:this.matches.has(idx));}
 confirm(value:ImportDetail){if(this.busy||!this.active||!this.runner.valid(this.scope))return false;this.confirmed=true;return this.send(value);}
 send(value:ImportDetail,idx?:number){return this.canSend(idx)?this.runner.start(value,idx===undefined?this.matches:new Map([[idx,this.matches.get(idx)!]]),this.scope):false;}
}
