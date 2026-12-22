// Synthetic browser fixture. Real reader, player, bookmarks and progress hooks;
// no server, credentials, uploaded text or production data.
import {createRoot} from 'react-dom/client';
import {useState} from 'react';
import {PreferencesProvider,usePreferences} from '../src/features/reading/PreferencesProvider';
import {PlayerProvider,usePlayer} from '../src/features/player/PlayerProvider';
import {SectionPage} from '../src/pages/section/SectionPage';
import {paragraphs} from '../src/features/history/paragraph-offsets';
import {jumpBookmark} from '../src/features/reading/offset-mapping';
import '../src/style.css';
import '../src/shell.css';
import '../src/theme/Theme';
import workerFixture from '../../tests/fixtures/fe-17-worker.json';
import producerEdges from '../../tests/fixtures/fe-17-producer-edges.json';

const count=Number(new URLSearchParams(location.search).get('paragraphs')||5000);
const wordFixture=new URLSearchParams(location.search).has('words');
const fixtureData=producerEdges.find(f=>f.name===new URLSearchParams(location.search).get('edge'))||workerFixture;
const text=wordFixture?fixtureData.text:Array.from({length:count},(_,i)=>`第${i+1}段。这是用于滚动回归的合成正文。山间的风吹过树梢，河水沿着石岸流向远方。`.repeat(2)).join('\n');
const ps=paragraphs(text),chars=Array.from(text).length;
const row={id:'s',title:'合成阅读节',position:0,version:1,char_count:chars,revision_number:1,audio:{state:'current',rendition_count:1}};
const directory={id:'b',title:'合成书籍',author:'测试',version:1,cover_url:null,chapters:[{id:'c',title:'合成章',version:1,position:0,sections:[row]}]};
const rendition={id:'a',revision_id:'r',revision_number:1,is_current_revision:true,provider_label:'合成',model_display_name:'合成模型',voice_display_name:'静音',options:{speed:1},duration_ms:120000,byte_size:1920044,created_at_ms:1,file_url:'/api/v1/audio/a/file'};
const audio={section_id:'s',current_revision_id:'r',selected_rendition_id:null,effective_rendition_id:'a',items:[rendition],active_jobs:[]};
const detail={...row,book_id:'b',book_title:directory.title,chapter_id:'c',chapter_title:'合成章',current_revision:{id:'r',number:1,char_count:chars},prev:null,next:null};
const prefs={theme:'light',font_family:wordFixture?'serif':'sans',font_size:28,line_height:2.2,reader_width:'medium',style:'reading-room',reader_background:'theme',reader_text:'theme',playback_rate:1};
const timings={rendition_id:'a',section_id:'s',revision_id:'r',current_revision_id:'r',cue_version:'stored-chunks-v1',offset_unit:'unicode_codepoint',time_unit:'millisecond',quality:'chunk',duration_ms:120000,chunks:[{start_char:0,end_char:(ps[30]?.start??chars),start_ms:0,end_ms:60000},{start_char:(ps[30]?.start??chars),end_char:(ps[60]?.start??chars),start_ms:60000,end_ms:90000},{start_char:(ps[60]?.start??chars),end_char:chars,start_ms:90000,end_ms:120000}]};
if(wordFixture&&fixtureData!==workerFixture){timings.chunks=fixtureData.timings.chunks.map(c=>({start_char:0,end_char:chars,start_ms:c.start*1000,end_ms:c.end*1000}));if(!timings.chunks.length)timings.quality='unavailable';}
const bookmark=(offset:number,id:string)=>({id,book_id:'b',book_title:directory.title,chapter_id:'c',chapter_title:'合成章',section_id:'s',section_title:row.title,revision_id:'r',revision_number:1,char_offset:offset,is_current_revision:true,excerpt:'合成正文',note:'',created_at_ms:1});
const fixture=(window as any).__reader={route:'s',polls:0,progress:[],audioProgress:[],traffic:[],legacyReads:0,bookmarkWrites:[],bookmarks:ps.slice(1,10).map((p,i)=>bookmark(p.start,String(i))),audio,held:[] as (()=>void)[],hold:false,fail:false};
if(wordFixture){
 fixture.words=structuredClone(fixtureData.timings.words);
 fixture.worker=workerFixture.producer;
 fixture.mode='word';fixture.status='done';fixture.timingPolls=0;fixture.text=text;fixture.shift=0;fixture.reads=[];
 fixture.refresh=()=>window.dispatchEvent(new CustomEvent('taleshelf:alignment-changed',{detail:'a'}));
 for(const key of ['mode','status','shift']){let value=fixture[key];Object.defineProperty(fixture,key,{get:()=>value,set:next=>{value=next;queueMicrotask(fixture.refresh);}});}
}
fixture.jump=(offset:number)=>jumpBookmark(document.querySelector('.section-main')!,offset);
const clone=(v:unknown)=>structuredClone(v);
const api:any={
 requestWithMeta:async(path:string,options:any={})=>{
  if(wordFixture&&path==='/me/preferences'&&options.method==='PATCH')Object.assign(prefs,JSON.parse(options.body));
  if(!wordFixture||path!=='/audio/{id}/timings')return {body:prefs,etag:'"1"'};
  fixture.timingPolls++;fixture.reads.push({path,options});
  const mode=fixture.mode,status=fixture.status,shift=fixture.shift;
  if(fixture.timingHeld)await new Promise<void>(resolve=>fixture.held.push(resolve));
  if(mode==='missing')throw Error('Synthetic missing v1');
  const chunks=structuredClone(fixtureData.timings.chunks);
  const words=fixture.words.map((w:any)=>({...w,start:w.start+shift,end:w.end+shift}));
  const body=mode==='malformed'?{version:2}:mode==='truncated'?{version:1,granularity:'word',chunks:[{range:[0,text.length-1],start:0,end:120}],words}:{version:1,granularity:mode==='chunk'?'chunk':'word',chunks,...(mode==='chunk'?{}:{words})};
  return {body,headers:new Headers({'x-rendition-id':mode==='wrong-id'?'other':'a','x-section-id':mode==='wrong-section'?'other':'s','x-revision-id':mode==='wrong-revision'?'other':'r','x-current-revision-id':mode==='wrong-current'?'other':'r','x-alignment-status':status})};
 },
 request:async(path:string,options:any={})=>{
  if(path==='/sections/{id}/audio'){
   fixture.polls++;
   const result=clone({...fixture.audio,section_id:options.pathParams.id});
   if(fixture.hold)await new Promise<void>(resolve=>fixture.held.push(resolve));
   if(fixture.fail)throw Error('合成音频读取失败');
   return result;
  }
  if(path==='/books/{id}')return clone({...directory,chapters:[{...directory.chapters[0],sections:[{...row,id:fixture.route}]}]});
  if(path==='/sections/{id}')return clone({...detail,id:options.pathParams.id});
  if(path==='/sections/{id}/text')return {revision_id:'r',number:1,char_count:chars,text};
  if(path==='/books/{id}/tts-defaults')return null;
  if(path==='/audio/{id}/timings'){fixture.legacyReads++;return clone(timings);}
  if(path==='/audio/{id}/alignment'){
   if(options.method==='POST'){fixture.forceCalls=(fixture.forceCalls||0)+1;fixture.status='queued';return {status:'queued'};}
   return {status:fixture.status??'done',granularity:fixture.mode==='word'?'word':'chunk'};
  }
  if(path==='/playback/progress'){if(options.method==='PUT'){const body=JSON.parse(options.body);fixture.audioProgress.push(body);fixture.traffic.push({channel:'audio',time:document.querySelector<HTMLAudioElement>('audio:not([data-preview-audio])')?.currentTime,at:performance.now(),body});return;}return {items:[]};}
  if(path==='/books/{book_id}/reading-progress'){const body={...JSON.parse(options.body),book_id:options.pathParams.book_id};fixture.progress.push(body);fixture.traffic.push({channel:'reading',time:document.querySelector<HTMLAudioElement>('audio:not([data-preview-audio])')?.currentTime,at:performance.now(),body});return {};}
  if(path==='/bookmarks'&&options.method==='POST'){
   const payload=JSON.parse(options.body);fixture.bookmarkWrites.push(payload);
   if(payload.section_id!==fixture.route||payload.revision_id!=='r')throw Error('Bookmark identity mismatch');
   const item=bookmark(payload.char_offset,'created');fixture.bookmarks.push(item);return clone(item);
  }
  if(path==='/bookmarks')return {items:clone(fixture.bookmarks.filter(b=>b.section_id===fixture.route)),next_cursor:null};
  throw Error(`Unexpected fixture API ${path}`);
 }
};
function Reader(){
 const preferences=usePreferences();if(wordFixture)fixture.preferences=preferences.change;
 const player=usePlayer(),[section,setSection]=useState('s');
 fixture.player=player;fixture.section=(id:string)=>{fixture.route=id;setSection(id);};
 return <SectionPage api={api} params={{bookId:'b',chapterId:'c',sectionId:section}} headerActions={document.getElementById('tools')}/>;
}
document.documentElement.dataset.theme='light';
// Only supply the shell's viewport geometry. Reader styling is production CSS.
const docScroll=new URLSearchParams(location.search).has('documentScroll');
const style=document.createElement('style');style.textContent=docScroll?'#tools{position:sticky;top:0;z-index:2;height:56px;display:flex;align-items:center;overflow:auto;background:var(--surface)}':'#tools{height:56px;display:flex;align-items:center;overflow:auto}#root{height:calc(100dvh - 56px)}.section-layout{height:100%}.section-main{height:100%;overflow-y:auto}.section-column{height:100%}';document.head.append(style);
if(wordFixture&&docScroll)style.textContent+='@media(min-width:768px){body{overflow:hidden}#root{height:calc(100dvh - 56px)}.section-layout,.section-column{height:100%}.section-main{height:100%;overflow-y:auto}}';
createRoot(document.getElementById('root')!).render(<PreferencesProvider api={api} actor="synthetic"><PlayerProvider api={api}><Reader/></PlayerProvider></PreferencesProvider>);
