import type {Voice,Model} from './types';
/** 与服务端一致，在显示筛选和分页前优先匹配当前可用的具体条目。 */
export function effectiveVoices(rows:Voice[],model:string){
 const result=new Map<string,Voice>();
 for(const v of rows)if(v.present&&v.model_key==='')result.set(v.voice_key,v);
 for(const v of rows)if(v.present&&v.model_key===model)result.set(v.voice_key,v);
 return [...result.values()].sort((a,b)=>compareText(a.display_name,b.display_name)||compareText(a.id,b.id));
}
function compareText(a:string,b:string){const x=Array.from(a),y=Array.from(b);for(let i=0;i<Math.min(x.length,y.length);i++){const d=x[i].codePointAt(0)!-y[i].codePointAt(0)!;if(d)return d;}return x.length-y.length;}
export function sortModels(rows:Model[]){return [...rows].sort((a,b)=>a.sort_order-b.sort_order||compareText(a.display_name,b.display_name)||compareText(a.id,b.id));}
