import {useAutomaticNarration} from './AutomaticNarration';
import {usePlannerChoice,autoOptions,plannerHeaders,type PlannerVersion,type NarrationOptions} from './PlannerChoice';
import {useQualityConsent,qualityHeaders} from './QualityConsent';
import {generationBodyRef,type openingPoint} from "./generationGesture";
import {useEffect,useMemo,useRef,useState} from 'react';
import {ApiError} from '../../api/client';
import {Sheet} from '../../ui/Sheet';
import {Button} from '../../ui/Button';
import {Banner} from '../../ui/Banner';
import {VoiceSource,useVoiceSource,versionHeader,type Selection} from './VoiceSource';
import {uncertainWrite} from './preset-selection';
import {json,message,text as textView,type Api,type Text as SectionTextView} from '../library/data';
import {DemoGenerations} from './DemoGenerations';
import {DemoNotice} from './DemoProvider';
import {focusIntent} from '../reading/focus-intent';
import {FactoryOptionsEditor} from './FactoryOptionsEditor';
import {FactoryRulesEditor} from './FactoryRulesEditor';
import {factoryDiagnosticMessage,factoryOptionDraft,factoryParameters,factoryRuleValidation,type FactoryBreak,type FactoryDiagnostic,type FactoryOptions,type FactoryReading} from './factory';
import type {Options} from './types';
import './GenerateSheet.css';
type FactoryAttemptPayload={options:FactoryOptions;revisionId:string;readings:FactoryReading[];breaks:FactoryBreak[]};
type Attempt={payload:Selection;key:string;quality?:number;planner:PlannerVersion;extra:NarrationOptions;version:number;factory?:FactoryAttemptPayload};
type Rules={revisionId:string;readings:FactoryReading[];breaks:FactoryBreak[]};

export function GenerateSheet({opening,api,sectionId,bookId,title,revision,revisionText,revisionNumber,onClose,onQueued}:{opening?:ReturnType<typeof openingPoint>;api:Api;sectionId:string;bookId:string;title:string;revision?:string;revisionText?:string;revisionNumber?:number;onClose:()=>void;onQueued:(job:string,exists?:boolean,intent?:ReturnType<typeof focusIntent>)=>void|Promise<void>}){
 const [attachGuard]=useState(()=>generationBodyRef(opening));
 const [saveDefault,setSaveDefault]=useState(true),[busy,setBusy]=useState(false),[error,setError]=useState(''),[attempt,setAttempt]=useState<Attempt|null>(null),[needsRefresh,setNeedsRefresh]=useState(false);
 const [diagnostic,setDiagnostic]=useState<FactoryDiagnostic|undefined>(undefined);
 const queued=useRef<string|null>(null),key=useRef({body:'',key:''}),alive=useRef(true),writing=useRef(false),defaultSaved=useRef(false),finished=useRef(false),operation=useRef<AbortController|null>(null);
 const locked=busy||!!attempt||!!queued.current,picker=useVoiceSource(api,bookId,locked);
 const {payload,configuration}=picker;
 const factory=picker.factory;
 const planner=usePlannerChoice(picker,{api,sectionId});
 const scope=payload?JSON.stringify([sectionId,payload,configuration,picker.version,planner.version,planner.extra]):'';
 const auto=useAutomaticNarration({api,section:sectionId,policy:planner.policy,scope:planner.narration?scope:'',locked:locked||planner.invalid});
 const quality=useQualityConsent(api,!planner.invalid?scope:'','本节',locked,!auto.active&&!factory&&!!payload);
 const extras:NarrationOptions=auto.grant?{...planner.extra,...autoOptions(planner.version,auto.grant)}:planner.extra;

 // Factory model options follow the loaded model defaults; explicit empty
 // percentages stay omitted while an explicit 0 stays 0.
 const optionModel=factory?picker.model:undefined;
 const optionKey=optionModel?`${optionModel.model_id}:${JSON.stringify(optionModel.default_options??{})}:${JSON.stringify(optionModel.option_schema)}`:'';
 const [optionState,setOptionState]=useState<{key:string;value:Options}>({key:'',value:{}});
 const optionDraft=optionModel?(optionState.key===optionKey?optionState.value:factoryOptionDraft(optionModel)):{};
 const parsed=optionModel?factoryParameters(optionModel.option_schema,optionDraft):{options:{},errors:{}};
 const optionsValid=Object.keys(parsed.errors).length===0;

 const [sectionText,setSectionText]=useState<SectionTextView|null>(null),[textError,setTextError]=useState(''),[textLoading,setTextLoading]=useState(false),[textRetry,setTextRetry]=useState(0),[textForceCurrent,setTextForceCurrent]=useState(false);
 useEffect(()=>{
  if(!factory){setTextError('');setTextLoading(false);return;}
  if(!textForceCurrent&&textRetry===0&&revision&&revisionText!==undefined){
   setSectionText({revision_id:revision,number:revisionNumber??1,char_count:Array.from(revisionText).length,text:revisionText});
   setTextError('');setTextLoading(false);
   return;
  }
  let active=true;setTextLoading(true);setTextError('');
  const query=!textForceCurrent&&revision?{revision_id:revision}:undefined;
  void api.request('/sections/{id}/text',{pathParams:{id:sectionId},...(query?{query}:{})})
   .then(raw=>{if(!active)return;setSectionText(textView(raw));setTextLoading(false);})
   .catch(()=>{if(active){setTextError('正文没有读取出来，请重试。');setTextLoading(false);}});
  return ()=>{active=false;};
 },[api,sectionId,factory,revision,revisionText,revisionNumber,textRetry,textForceCurrent]);
 const [ruleState,setRuleState]=useState<Rules>({revisionId:'',readings:[],breaks:[]});
 const activeRules:Rules=sectionText&&ruleState.revisionId===sectionText.revision_id?ruleState:{revisionId:sectionText?.revision_id??'',readings:[],breaks:[]};
 const sortedReadings=useMemo(()=>[...activeRules.readings].sort((a,b)=>a.start_char-b.start_char||a.end_char-b.end_char),[activeRules.readings]);
 const sortedBreaks=useMemo(()=>[...activeRules.breaks].sort((a,b)=>a.end_char-b.end_char),[activeRules.breaks]);
 const rulesError=factory&&sectionText?factoryRuleValidation(sortedReadings,sortedBreaks,sectionText.text,sectionText.revision_id,sectionText.char_count,optionModel?.model_key):'';
 function changeOptions(value:Options){setOptionState({key:optionKey,value});setError('');setDiagnostic(undefined);}
 function changeRules(next:{readings:FactoryReading[];breaks:FactoryBreak[]}){setRuleState({revisionId:sectionText?.revision_id??'',...next});setError('');setDiagnostic(undefined);}
 async function refreshVersions(){
  if(busy)return;
  setNeedsRefresh(false);setError('');setDiagnostic(undefined);setAttempt(null);
  if(!queued.current){setRuleState({revisionId:'',readings:[],breaks:[]});key.current={body:'',key:''};}
  picker.reload();setTextForceCurrent(true);setTextRetry(n=>n+1);
 }
 function refreshText(){if(busy)return;setTextError('');setDiagnostic(undefined);setTextRetry(n=>n+1);}

 useEffect(()=>{alive.current=true;return()=>{alive.current=false;operation.current?.abort();};},[]);
 useEffect(()=>{if(!attempt){setError('');setDiagnostic(undefined);}},[configuration,JSON.stringify(payload),planner.version,planner.invalid,JSON.stringify(extras),optionKey,JSON.stringify(activeRules),sectionText?.revision_id,factory]);

 async function submit(options:{skipDefault?:boolean}={}){
  if(writing.current||finished.current||!attempt&&!queued.current&&(!payload||planner.invalid||auto.invalid||factory&&(!sectionText||!optionsValid||!!rulesError||textLoading||!!textError)))return;
  writing.current=true;setBusy(true);setError('');setNeedsRefresh(false);
  const intent=focusIntent(document.activeElement as HTMLElement|null,false);
  async function notify(job:string,exists=false){await onQueued(job,exists,intent);}
  const abort=new AbortController();operation.current=abort;
  let admitted=attempt;
  try{
   if(!queued.current){
    if(!admitted){
     if(!payload)return;
     const version=await picker.confirm(abort.signal);
     if(!alive.current||abort.signal.aborted)return;
     const submittedFactory:FactoryAttemptPayload|undefined=factory&&sectionText
      ?{options:parsed.options,revisionId:sectionText.revision_id,readings:sortedReadings,breaks:sortedBreaks}:undefined;
     const body=JSON.stringify([sectionId,payload,version,quality.version,planner.version,extras,submittedFactory??null]);
     if(key.current.body!==body)key.current={body,key:crypto.randomUUID()};
     admitted={payload,key:key.current.key,version,planner:planner.version,extra:extras,quality:quality.version,factory:submittedFactory};setAttempt(admitted);
    }
    if(!alive.current||abort.signal.aborted)return;
    const requestBody=admitted.factory?{
      ...admitted.payload,
      options:admitted.factory.options,
      revision_id:admitted.factory.revisionId,
      ...(admitted.factory.readings.length?{readings:admitted.factory.readings}:{}),
      ...(admitted.factory.breaks.length?{breaks:admitted.factory.breaks}:{}),
    }:{...admitted.payload,...admitted.extra};
    const job=await api.request('/sections/{id}/generate',{method:'POST',pathParams:{id:sectionId},signal:abort.signal,...json(requestBody),headers:{'Content-Type':'application/json','Idempotency-Key':admitted.key,...versionHeader(admitted.payload,admitted.version),...(admitted.factory?{}:{...qualityHeaders(admitted.quality),...plannerHeaders(admitted.planner)})}}) as {id:string};
    if(typeof job?.id!=='string'||!job.id.trim())throw Error('无法确认入队结果，请重试。');
    if(!alive.current||abort.signal.aborted)return;
    queued.current=job.id;
   }
   if(!alive.current||abort.signal.aborted)return;
   // Explicit null also clears a legacy mixed default. Factory whole-section
   // sources cannot be stored as a book default.
   if(saveDefault&&!options.skipDefault&&!defaultSaved.current){
    if(!admitted){
     if(!picker.payload)throw Error('请先重新读取声音，或取消勾选「设为本书默认」后继续。');
     const version=await picker.confirm(abort.signal);
     if(!alive.current||abort.signal.aborted)return;
     admitted={payload:picker.payload,key:key.current.key||crypto.randomUUID(),version,planner:planner.version,extra:extras,quality:quality.version};
     setAttempt(admitted);
    }
    if(!admitted.factory){
     await api.request('/books/{id}/tts-defaults',{method:'PUT',pathParams:{id:bookId},signal:abort.signal,...json('preset_id' in admitted.payload?{...admitted.payload,reference_voice_id:null}:admitted.payload),headers:{'Content-Type':'application/json',...versionHeader(admitted.payload,admitted.version)}});
     defaultSaved.current=true;
    }
   }
   if(alive.current&&!abort.signal.aborted&&queued.current){await notify(queued.current);finished.current=true;}
  }catch(e){if(alive.current&&!abort.signal.aborted){
  if(e instanceof ApiError&&e.code==='JOB_EXISTS'&&e.jobId){await notify(e.jobId,true);finished.current=true;return;}
  const conflict=e instanceof ApiError&&(e.status===412||e.code==='VERSION_MISMATCH');
  const validationDiagnostic=e instanceof ApiError?e.diagnostic:undefined;
  setDiagnostic(validationDiagnostic);
   if(queued.current){
    if(conflict){setAttempt(null);setNeedsRefresh(true);setError('已加入队列，但本书默认声音没有保存：声音版本已更新。请重新读取声音后重试保存，或取消勾选「设为本书默认」后继续。');}
    else setError('已加入队列，但本书默认声音没有保存。请重试保存，或取消勾选「设为本书默认」后继续。');
  }else{
   if(!admitted||!uncertainWrite(e)){setAttempt(null);quality.reset();auto.reset();if(e instanceof ApiError&&!validationDiagnostic&&e.status!==422)picker.reload();}
   if(conflict){setNeedsRefresh(true);setError('正文或声音版本已更新，请重新读取核对后再提交。');}
   else setError(admitted&&uncertainWrite(e)?'入队结果尚未确认，请重试确认。':validationDiagnostic?factoryDiagnosticMessage(validationDiagnostic):message(e));
   }
  }}finally{intent.release();writing.current=false;if(alive.current)setBusy(false);}
 }
 const factoryBlocked=factory&&(!sectionText||!optionsValid||!!rulesError||textLoading||!!textError);
 const disabled=busy||(!attempt&&!queued.current&&(!payload||planner.invalid||auto.invalid||factoryBlocked));
 const reason=disabled&&!busy?(!payload?'请选择可用的声音':auto.invalid?'请先核对智能优化授权':textLoading?'正在读取本节原文':textError?'请先重新读取本节原文':!optionsValid?'请检查模型参数':rulesError||'请先完成本节设置'):undefined;
 return <DemoGenerations><Sheet open onClose={onClose} closeDisabled={busy} title="生成本节音频" subtitle={title} subtitleKind="book" wide sheet className="generate-sheet"><div className="body" ref={attachGuard}><DemoNotice/>{error&&<Banner kind="warn">{error}{needsRefresh&&<Button disabled={busy} onClick={()=>void refreshVersions()}>重新读取正文与声音</Button>}{queued.current&&!busy&&<Button disabled={busy} onClick={()=>{setSaveDefault(false);void submit({skipDefault:true});}}>跳过保存默认并继续</Button>}</Banner>}<VoiceSource source={picker}/>{factory&&<>
  {optionModel&&<FactoryOptionsEditor schema={optionModel.option_schema} value={optionDraft} onChange={changeOptions} errors={parsed.errors} disabled={locked} inherited={optionModel.default_options}/>}
  {textLoading?<p role="status">正在读取本节原文…</p>:textError?<Banner kind="warn">{textError}<Button disabled={locked} onClick={refreshText}>重新读取正文</Button></Banner>:sectionText?<FactoryRulesEditor key={sectionText.revision_id} text={sectionText.text} charCount={sectionText.char_count} revisionId={sectionText.revision_id} modelKey={optionModel?.model_key} readings={activeRules.readings} breaks={activeRules.breaks} onChange={changeRules} disabled={locked} diagnostic={diagnostic}/>:null}
  {sectionText&&<p className="p0-help">英文单词、缩写、品牌、数字和时间日期会按原文直接朗读，无需逐条填写读音；只有需要指定或更正读法时再添加读音。</p>}
  {rulesError&&<p role="alert" className="p0-help tts-field-error">{rulesError}</p>}
  {sectionText&&<p className="p0-help">本次按第 {sectionText.number} 版正文提交；读音和停顿只影响本次生成，不改原文和本书默认。 Factory 会生成整节音频、时间轴和质检报告。</p>}
 </>}{!factory&&<>{planner.control}{auto.control}{!auto.active&&!quality.disabled&&quality.control}{!auto.active&&quality.available&&quality.version===undefined&&<p className="p0-help">不勾选也可以生成音频。</p>}<label className="p0-check"><input type="checkbox" checked={saveDefault} disabled={busy} onChange={e=>setSaveDefault(e.target.checked)}/>设为本书默认</label></>}</div><div className="foot"><Button variant="primary" disabled={disabled} title={reason} onClick={()=>void submit()}>{busy?'正在加入队列…':queued.current?'继续':attempt?'重试确认入队':auto.active?'加入智能优化队列':'加入生成队列'}</Button>{attempt&&!queued.current&&!busy&&<Button onClick={()=>{setAttempt(null);quality.reset();auto.reset();setError('');setNeedsRefresh(false);key.current={body:'',key:''};}}>重新选择</Button>}<p>排队后可以在「生成队列」里暂停或调整顺序。</p></div></Sheet></DemoGenerations>;
}
