import type {Rendition} from './audio-data';
export function plannerLabel(version:Rendition['planner_version']) {
 return version==='cosy-zh-v2'||version==='vs-zh-v2'?'有声书 v2':version==='vs-zh-v1'?'中文分句 v1':'';
}
export function speedSummary(options:Rendition['options']) {return typeof options.speed==='number'&&options.speed!==1?`语速 ${String(Number(options.speed))}`:'';}
export function generatedDate(time:number,now=new Date()){
 const d=new Date(time);
 const year=d.getFullYear()===now.getFullYear()?'':d.getFullYear()+'年';
 const clock=[d.getHours(),d.getMinutes(),d.getSeconds()].map(n=>String(n).padStart(2,'0')).join(':');
 return `${year}${d.getMonth()+1}月${d.getDate()}日 ${clock} 入库`;
}
export function renditionDuration(ms:number){
 const seconds=Math.floor(ms/1000);
 const hours=Math.floor(seconds/3600),minutes=Math.floor(seconds/60)%60;
 if(ms>0&&seconds===0)return '不足1秒';
 return (hours?hours+'小时':'')+(minutes?minutes+'分':'')+(seconds%60||!seconds?seconds%60+'秒':'');
}
export function languages(values:readonly string[]) {return [...new Set(values.filter(v=>v.trim()!==''))];}
export function languageName(value:string) {return ({zh:'中文',en:'英语',ja:'日语',ko:'韩语',yue:'粤语'} as Record<string,string>)[value]??value;}
export function voiceQuery(q:string,language:string,cursor?:string|null) {return {...(q?{q}:{}),...(language?{language}:{}),...(cursor?{cursor}:{})};}
export function selectionItems(selected:boolean) {return [selected?'取消选定':'设为本节播放版本','删除'];}
export function selectionStatus(selected:string|null,effective:string|null) {return selected?'已设为本节播放版本。':effective?'已取消选定，将自动播放当前正文最新生成的版本。':'已取消选定。当前正文还没有音频。';}

export function filterLanguage(modelId:string,state:{modelId:string;value:string}) {return state.modelId===modelId?state.value:'';}
