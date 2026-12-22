// Development-only fixture: renders production components against synthetic API state.
import {createRoot} from 'react-dom/client';
import {useEffect,useState} from 'react';
import {SectionAudioPanel} from '../src/features/tts/SectionAudioPanel';
import {AlignmentMaintenance} from '../src/pages/admin/AlignmentMaintenance';
import {Sheet} from '../src/ui/Sheet';
import {Button} from '../src/ui/Button';
import type {Api} from '../src/features/library/data';
import type {Rendition,SectionAudio} from '../src/features/tts/audio-data';
import '../src/style.css';import '../src/shell.css';import '../src/features/tts/SectionAudioPanel.css';import '../src/pages/admin/Providers.css';
import '../src/pages/admin/Users.css';import './alignment.css';
const query=new URLSearchParams(location.search),system=matchMedia('(prefers-color-scheme: dark)');document.documentElement.dataset.theme=query.get('theme')??(system.matches?'dark':'light');
let forceCalls=0,backfillCalls=0,selectCalls=0,playCalls=0;
const preview=()=>({...stats,current_stt_version:3,batch_eligible:stats.eligible,skipped_content:0,skipped_media:0,skipped_incomplete:0,skipped_repair:0,preview_token:'f'.repeat(64)});
const initial={total:42,eligible:12,queued:2,running:0,word_complete:28,failed:0};let stats={...initial};
const ready={status:'done',granularity:'word'} as const;
const audioWarning={level:'warning',unspoken_ratio:0.0183,worst_chunk_ratio:0.12,unspoken_units:176,units:9622};
const alignments:Record<string,unknown>={
 hd:{...ready},
 turbo:{...ready},
 ara:{...ready},
};
const scenarios=query.get('scenario')??'three';
if(scenarios==='failures')stats={total:12,eligible:1,queued:0,running:0,word_complete:11,failed:1};
const makeRendition=(id:string,preset:string,revision_number=2,is_current_revision=true):Rendition=>({
 id,revision_id:`rev${revision_number}`,revision_number,is_current_revision,provider_label:'合成来源',
 model_display_name:id==='ara'?'Ara':'Speech 2.8',voice_display_name:id==='ara'?'Ara 音色':'清晰中文',preset_name:preset,
 duration_ms:446150,byte_size:12000,created_at_ms:1,options:id==='turbo'?{speed:1.1}:{},file_url:`/api/v1/audio/${id}/file`,
} as Rendition);
const hdRendition=makeRendition('hd','Speech 2.8 HD'),turboRendition=makeRendition('turbo','Speech 2.8 Turbo'),araRendition=makeRendition('ara','Ara');
const oldAraRendition=makeRendition('ara','Ara',1,false);
let renditions:Rendition[]=[hdRendition,turboRendition,araRendition];
let initialSelected:string|null='hd';
if(scenarios==='single')renditions=[hdRendition];
if(scenarios==='unselected')initialSelected=null;
if(scenarios==='mediaIssues'){
 turboRendition.media_check={state:'missing'};
 araRendition.media_check={state:'repeat'};
}
if(scenarios==='issues'){
 alignments.turbo={status:'failed',granularity:'chunk',failure_reason:'speech_unreachable',audio_incomplete:audioWarning};
 alignments.ara={status:'done',granularity:'word',audio_incomplete:audioWarning};
}
if(scenarios==='revisions'||scenarios==='selectedOld')renditions=[hdRendition,turboRendition,oldAraRendition];
if(scenarios==='selectedOld')initialSelected='ara';
const api={request:async(path:string,options?:{method?:string;pathParams?:{id?:string};query?:Record<string,string>})=>{
 if(query.get('readError')==='1')throw Error('synthetic read failure');
 if(path==='/audio/{id}/alignment'){
  const id=options?.pathParams?.id??'hd';
  if(options?.method==='POST'){forceCalls++;await new Promise(r=>setTimeout(r,250));alignments[id]={status:'queued',granularity:'chunk'};return {status:'queued'};}
  return structuredClone(alignments[id]??{...ready});
 }
 if(path==='/admin/alignment/failures/{id}/retry'){
  const ticket={rendition_id:options?.pathParams?.id,generation:2};
  if(options?.method==='POST'){
   stats={...stats,eligible:0,failed:0,queued:1};
   return ticket;
  }
  await new Promise(r=>setTimeout(r,1000));
  stats={...stats,word_complete:stats.total,queued:0};
  return {...ticket,status:'ready',reason:null,latest:null,previous:null};
 }
 if(path==='/admin/alignment/failures'){
  const q=options?.query??{};
  const matches='reader 合成书主'.includes(q.user??'')&&'合成书'.includes(q.book??'')&&(!q.category||q.category==='speech_unreachable');
  const items=Array.from({length:matches?stats.failed:0},(_,i)=>({generation:1,media:'unchecked',previous:null,owner_id:'owner1',username:'reader',display_name:'合成书主',book_id:'book1',book_title:'合成书',trashed:true,chapter_id:'chapter1',chapter_title:'重名章',section_id:'section1',section_title:'重名节',revision_number:1,is_current_revision:false,rendition_id:'version'+i,created_at_ms:1711111111111,model_display_name:'合成模型',voice_display_name:'参考声音',duration_ms:1200,selected:true,effective:true,updated_at_ms:1711112222222,attempts:2,category:'speech_unreachable',stt_version:null,audio_incomplete:null}));
  return {items,stats:preview(),last_test_at_ms:null,last_test_result:null,filtered_total:items.length,next_cursor:null,current_stt_version:3,last_successful_test_at_ms:null};
 }
 if(path==='/admin/alignment/backfill'){
  if(options?.method==='POST'){backfillCalls++;await new Promise(r=>setTimeout(r,250));const accepted=stats.eligible;stats={...stats,eligible:0,failed:0,queued:stats.queued+accepted};return {accepted,stats:preview()};}
  return preview();
 }
 if(path==='/books/{id}/tts-defaults')return null;
 throw Error('Unexpected fixture path '+path);
}} as unknown as Api;
let refreshPanel=()=>{};
Object.assign(window,{alignmentFixture:{
 counts:()=>({forceCalls,backfillCalls,selectCalls,playCalls}),
 setStats:(v:typeof stats)=>{stats=v;},
 setAlignment:(id:string,v:unknown)=>{alignments[id]=v;},
 setSelected:(id:string|null)=>{selectCalls++;window.dispatchEvent(new CustomEvent('alignment-fixture-select',{detail:id}));},
 remount:()=>refreshPanel(),
}});
function Fixture(){
 const[open,setOpen]=useState(false),[selected,setSelected]=useState<string|null>(initialSelected),[playing,setPlaying]=useState<string|null>(null),[panelKey,setPanelKey]=useState(0);
 useEffect(()=>{
  refreshPanel=()=>setPanelKey(n=>n+1);
  const listener=(event:Event)=>setSelected((event as CustomEvent<string|null>).detail);
  window.addEventListener('alignment-fixture-select',listener);
  return()=>window.removeEventListener('alignment-fixture-select',listener);
 },[]);
 const value={section_id:'synthetic-section',current_revision_id:'rev2',selected_rendition_id:selected,effective_rendition_id:selected??renditions[0]?.id??null,items:renditions,active_jobs:[]} as SectionAudio;
 const panel=<SectionAudioPanel key={panelKey} api={api} value={value} error="" notice="" busy={false} playing={playing} defaults={null} number={2} generate={()=>{}} quick={()=>{}} refresh={()=>{}} play={r=>{playCalls++;setPlaying(r.id);}} select={id=>{selectCalls++;setSelected(id);}} remove={()=>{}} act={()=>{}}/>;
 return <main className="p0-main"><header><h1>{query.get('surface')==='admin'?'语音来源':'合成章节'}</h1></header>{query.get('surface')==='admin'?<section className="providers"><AlignmentMaintenance api={api} stt={{version:3,enabled:true,endpoint_url:"https://stt.invalid",model:"mock",has_api_key:false,segment_max_seconds:30,timeout_seconds:15,health_status:"ok",last_checked_at_ms:null,last_latency_ms:null,last_observation_id:null,last_test_at_ms:null,last_test_result:null}}/></section>:<><p>今天的合成正文仅用于验证字幕操作入口。音频播放与后台对齐互不阻塞。</p><Button onClick={()=>setOpen(true)}>本节音频</Button><aside className="alignment-fixture-desktop"><h2>本节音频</h2>{panel}</aside><Sheet open={open} onClose={()=>setOpen(false)} title="本节音频" className="section-audio-sheet">{open&&panel}</Sheet></>}</main>;
}
createRoot(document.getElementById('root')!).render(<Fixture/>);
