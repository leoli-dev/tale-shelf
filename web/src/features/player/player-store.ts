import type {Book} from '../library/data.ts';
import type {Rendition,SectionAudio} from '../tts/audio-data.ts';
export type Track={id:string;title:string;chapterId:string};
export type Sleep={kind:'end';rendition:string}|{kind:'minutes';deadline:number;minutes:number}|null;
export type PlayerState={phase:'idle'|'ready'|'loading'|'playing'|'paused'|'waiting_next'|'ended';book:Book|null;queue:Track[];index:number;rendition:Rendition|null;versions:Rendition[];position:number;duration:number;waiting:SectionAudio|null;ready:boolean;checking:boolean;error:string;sleep:Sleep;rate:number};
export const initialState=():PlayerState=>({phase:'idle',book:null,queue:[],index:-1,rendition:null,versions:[],position:0,duration:0,waiting:null,ready:false,checking:false,error:'',sleep:null,rate:1});
export function sequence(book:Book):Track[]{return book.chapters.flatMap(c=>c.sections.map(s=>({id:s.id,title:s.title,chapterId:c.id})));}
export function resumePosition(p:{position_ms:number;completed:boolean}|undefined){return p&&!p.completed?Math.max(0,p.position_ms-3000)/1000:0;}
export function nextIndex(state:Pick<PlayerState,'queue'|'index'>,delta=1){const index=state.index+delta;return index>=0&&index<state.queue.length?index:-1;}
export function sleepDue(sleep:Sleep,now:number,rendition:string,ended=false){return !!sleep&&(sleep.kind==='minutes'?now>=sleep.deadline:ended&&sleep.rendition===rendition);}
