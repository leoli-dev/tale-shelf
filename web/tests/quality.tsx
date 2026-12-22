// Vite-only fixture. No account or service needed. Media blocked by CSP.
import {createRoot} from 'react-dom/client';
import {useState} from 'react';
import {PreferencesProvider} from '../src/features/reading/PreferencesProvider';
import {PlayerProvider} from '../src/features/player/PlayerProvider';
import {QualityHost} from '../src/features/tts/QualityReport';
import {QueueHistory} from '../src/pages/queue/QueueHistory';
import {JobRow} from '../src/pages/queue/JobRow';
import {BatchGroup} from '../src/pages/queue/BatchGroup';
import '../src/pages/queue/Queue.css';
import {GenerateSheet} from '../src/features/tts/GenerateSheet';
import {BatchGenerateSheet} from '../src/features/tts/BatchGenerateSheet';
import {SectionAudioPanel} from '../src/features/tts/SectionAudioPanel';
import {SttSettingsCard} from '../src/pages/admin/SttSettingsCard';
import {Button} from '../src/ui/Button';
import {book,fixture} from './quality-fixture.mjs';
import '../src/style.css';
import '../src/ui/Panels.css';
import '../src/shell.css';
const params=new URLSearchParams(location.search);
document.documentElement.dataset.siteStyle=params.has('glass')?'orbit-glass':'reading-room';
document.documentElement.dataset.theme=params.has('dark')?'dark':'light';
const scenario=params.get('case')??'';
const {api,jobs,calls,reports}=fixture(params.has('empty'),scenario);
Object.assign(window,{qualityCalls:calls});
api.requestWithMeta=async()=>({body:{theme:document.documentElement.dataset.theme,font_family:'sans',font_size:18,line_height:1.8,reader_width:'medium',style:params.has("glass")?"orbit-glass":"reading-room",reader_background:'theme',reader_text:'theme',playback_rate:1},etag:'"1"'});

if(scenario.startsWith('local'))document.addEventListener('keydown',e=>{
 if(e.shiftKey&&e.code==='KeyL')document.querySelector('audio[aria-label="私下试听待复核音频"]')?.dispatchEvent(new Event('playing'));
});
const reorder={active:null,register(){},blur(){}};
const batch={active_count:1,completed:0,failed:0,canceled:0,remaining_chars:0,eta_seconds:null,total:1,created_at_ms:1,chars_per_second:null,finished_at_ms:null};
const noop=()=>{};
const ordinary={...jobs.find(j=>j.id==='hold'),id:'ordinary',section_id:'ordinary',section_title:'普通暂停',quality:null};
const protectedJobs=jobs.filter(j=>j.id==='hold');
if(params.has('partial'))protectedJobs.push(ordinary);
const groups=[protectedJobs,jobs.filter(j=>j.id==='member')];
function App(){
 const [dialog,set]=useState(''),[,update]=useState(0);
 const close=()=>set('');
 function control(id,action){
  if(action==='resume'&&id===ordinary.id){
   ordinary.status='queued';update(n=>n+1);return;
  }
  if(action!=='pause')return;
  if(id===ordinary.id){ordinary.status='paused';update(n=>n+1);return;}
  const j=jobs.find(j=>j.id===id);
  j.status=reports[id].recovery.job_status='paused';
  update(n=>n+1);
 }
 const original={quality_job_id:'passed',check_only:params.has('checkOnly'),id:'original',file_url:'/api/v1/audio/original/file',revision_id:'rev-review',revision_number:2,is_current_revision:true,provider_label:'合成服务甲',model_display_name:'原模型',voice_display_name:'测试音色',options:{},duration_ms:9000,byte_size:2000,created_at_ms:2};
 const local=scenario.startsWith('local');
 const checked=local&&calls.some(c=>c.path==='/jobs/audio/{id}/check');
 const repaired=checked&&calls.some(c=>c.body?.action==='repair');
 const versions=local?[{...original,check_job_id:checked&&!repaired?'review':null},...repaired?[{...original,id:'repaired',file_url:'/api/v1/audio/repaired/file',repair_of:'original',created_at_ms:3}]:[]]:[];
 const shared={api,onClose:close,onQueued:close};
 return <PreferencesProvider api={api} actor="quality-fixture"><PlayerProvider api={api}>
  <h1>质检合成验收</h1><p>仅用合成数据，媒体已禁用。队列和节音频共用内存任务，刷新页面重置。当前场景为 {scenario||'正常'}。
  </p><p>可在地址末尾加 ?case=412（提交换模失效）、?case=quote412（报价失败）、?case=422（裁决或修复后任务失效）、?case=unknown（首次写入丢失回执）、?case=exhaust（修复耗尽）。?partial 展示同批里仅部分节需要质检处理。页面底部显示模拟写入。</p>
  <SttSettingsCard api={api} onChange={noop}/>
  <Button onClick={()=>set('single')}>单节生成</Button>
  <Button onClick={()=>set('batch')}>批量生成</Button>
  {dialog==='single'&&<GenerateSheet {...shared} sectionId="s" bookId="book" title="合成节"/>}
  {dialog==='batch'&&<BatchGenerateSheet {...shared} book={book} initialScope={{kind:'book'}} selectedIds={['s']} onReselect={close}/>}
  <h2>队列与历史</h2>
  <QualityHost api={api} refresh={()=>update(n=>n+1)}>
   <div className="queue-page">
    <ul className="p0-jobs bt-batches">
     {jobs.filter(j=>['review','retry','repair','reserved'].includes(j.id)).map(job=><JobRow key={job.id} job={job} busy={false} filtered reorder={reorder} act={control}/>)}
     {groups.map(members=>{
      const [j]=members;
      const status=members.some(m=>m.status==='running')?'running':members.some(m=>m.status==='queued')?'queued':'paused';
      return <BatchGroup key={j.id} batch={{...batch,id:j.batch_id,job_ids:members.map(m=>m.id),label:j.section_title,status,total:members.length,active_count:members.length}}
       jobs={members} busy={false} act={async a=>members.forEach(m=>control(m.id,a))} jobAct={control}/>;
     })}
    </ul>
    <QueueHistory items={jobs.filter(j=>j.status==='failed')} reorder={reorder} busy={false} act={noop}/>
   </div>
  </QualityHost>
  <h2>节音频</h2>
  {local&&<p>从「…」里的「检查漏读和复读」开始。媒体已禁用。打开试听复核后可按 Shift+L 模拟试听事件，再确认第 3 段。此页模拟立即复检通过。</p>}
  <SectionAudioPanel api={api} value={{section_id:'s',current_revision_id:local?'rev-review':'rev',selected_rendition_id:null,effective_rendition_id:local?'original':null,items:[...versions,{file_url:'/api/v1/audio/audio-old/file',id:'audio-old',quality_job_id:'passed',revision_id:'rev-passed',revision_number:1,is_current_revision:false,provider_label:'合成服务甲',model_display_name:'原模型',voice_display_name:'旧版合成音',options:{},duration_ms:4000,byte_size:2000,created_at_ms:1}],active_jobs:jobs.filter(j=>local?checked&&!repaired&&j.id==='review':j.quality.current_revision&&j.status!=='completed').map(j=>({...j,section_id:'s',voice_display_name:j.section_title}))}}
   error="" notice="" busy={false} playing={null} defaults={null} number={2} generate={()=>set('single')} quick={noop}
   refresh={()=>update(n=>n+1)} play={noop} select={noop} remove={noop} act={control}/>
  <pre style={{whiteSpace:'pre-wrap',overflowWrap:'anywhere'}}>{JSON.stringify(calls.filter(c=>c.body),null,2)}</pre>
 </PlayerProvider></PreferencesProvider>;
}
createRoot(document.getElementById('root')!).render(<App/>);
