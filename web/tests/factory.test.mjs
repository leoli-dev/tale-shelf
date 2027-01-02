import {test} from 'node:test';
import assert from 'node:assert/strict';
import {register} from 'node:module';
import React from 'react';
import {renderToStaticMarkup} from 'react-dom/server';
import {create,act} from 'react-test-renderer';
register('./tsx-hooks.mjs',import.meta.url);
globalThis.IS_REACT_ACT_ENVIRONMENT=true;
globalThis.document??={addEventListener(){},removeEventListener(){},activeElement:null,body:null};
const {ApiError,createApiClient}=await import('../src/api/client.ts');
const {SessionContext}=await import('../src/api/session.ts');
const {
  factoryDiagnosticLocation,factoryDiagnosticMessage,
  factoryBatchStage,factoryBatchSynthesisPercent,factoryFailureSummary,factoryFullRetryAllowed,factoryJobSynthesizing,factoryJobTitle,factoryOptionsSummary,
  factoryOrigin,factoryParameters,factoryReadingLimit,factoryReasonLabels,factoryRetryDecision,
  factoryRuleValidation,factoryTimeLabel,factoryWarningExcerpt,factoryWarningTime,
  historyRetainsBeyond30Days,isFactoryJob,isFactoryRendition,jobControlRequest,utf16OffsetToCodepoint,
} = await import('../src/features/tts/factory.ts');
const {factoryQualityMetaView,factoryWarningPageView}=await import('../src/features/tts/factory-quality.ts');
const {warningSectionHref,playRenditionAt,currentWarningLocate,clearWarningLocate,cancelWarningLocate,currentWarningLocateFailure,clearWarningLocateFailure}=await import('../src/features/reading/warning-locate.ts');
const {jobPresentation}=await import('../src/features/queue/data.ts');
const {DemoProvider}=await import('../src/features/tts/DemoProvider.tsx');
const {QualityHost,FactoryQualityLink}=await import('../src/features/tts/QualityReport.tsx');
const {GenerateSheet}=await import('../src/features/tts/GenerateSheet.tsx');
const {BatchGenerateSheet}=await import('../src/features/tts/BatchGenerateSheet.tsx');
const {ReferenceVoicePicker}=await import('../src/features/voices/ReferenceVoicePicker.tsx');
const {RenditionItem}=await import('../src/features/tts/RenditionItem.tsx');
const {AddProviderSheet}=await import('../src/pages/admin/AddProviderSheet.tsx');
const {ProviderDetail}=await import('../src/pages/admin/ProviderDetail.tsx');
const {JobCard}=await import('../src/features/tts/JobCard.tsx');
const {QueueHistory,QueueHistoryPager}=await import('../src/pages/queue/QueueHistory.tsx');
const {Sheet}=await import('../src/ui/Sheet.tsx');

const h=React.createElement,noop=()=>{};
const textOf=node=>node==null||typeof node==='boolean'?'':typeof node==='string'||typeof node==='number'?String(node):Array.isArray(node)?node.map(textOf).join(''):(node.children??[]).map(textOf).join('');
const buttons=root=>root.findAll(n=>n.type==='button');
const buttonByText=(root,text)=>buttons(root).find(b=>textOf(b).trim()===text);
const settle=async()=>{await act(async()=>{for(let i=0;i<8;i++)await Promise.resolve();await new Promise(r=>setImmediate(r));});};
const openSheet=(root,title)=>root.findAllByType(Sheet).find(s=>s.props.open&&String(s.props.title??'').includes(title));

// Shared Factory fixtures mirroring the public wire contract.
const voiceId='00000000-0000-4000-8000-0000000000b1';
const optionSchema={fields:[
  {key:'speed',label:'语速',type:'number',default:1.0,min:0.8,max:1.3},
  {key:'max_failed_char_percent',label:'未通过质检字数上限（%，留空采用服务设置）',type:'number',default:null,min:0,max:100},
]};
const factoryModel=extra=>({
  model_id:'fm',model_key:'qwen3-tts',provider_kind:'factory',provider_label:'Speech Factory',
  model_display_name:'Qwen3-TTS',online:true,requires_transcript:true,incompatible_reference_ids:[],
  languages:['zh'],option_schema:optionSchema,default_options:{speed:1.0},...extra,
});
const breezeModel=()=>factoryModel({model_id:'m-breeze',model_key:'breeze-tts-2',model_display_name:'Breeze TTS 2'});
const refVoice=extra=>({
  id:voiceId,name:'我的声音',language:'zh',duration_ms:5000,byte_size:1000,transcript:'甲乙丙丁',
  has_transcript:true,minimax_eligible:false,default_book_count:0,version:3,
  audio_url:`/api/v1/reference-voices/${voiceId}/audio`,...extra,
});
const disabledFlow={version:1,mode:'disabled',ready:false,steps:[],limit:0,listen:'off',sends_data:false};

test('Factory options load model defaults, preserve explicit 0 and omit an empty percentage',()=>{
 const draft={};
 assert.deepEqual(factoryParameters(optionSchema,draft),{options:{speed:1},errors:{}});
 assert.deepEqual(factoryParameters(optionSchema,{max_failed_char_percent:''}),{options:{speed:1},errors:{}});
 assert.deepEqual(factoryParameters(optionSchema,{max_failed_char_percent:'0'}),{options:{speed:1,max_failed_char_percent:0},errors:{}});
 assert.deepEqual(factoryParameters(optionSchema,{speed:'1.2',max_failed_char_percent:5}),{options:{speed:1.2,max_failed_char_percent:5},errors:{}});
 assert.ok(factoryParameters(optionSchema,{speed:'1.4'}).errors.speed);
 assert.ok(factoryParameters(optionSchema,{max_failed_char_percent:'101'}).errors.max_failed_char_percent);
 assert.ok(factoryParameters(optionSchema,{speed:''}).errors.speed);
 assert.equal(factoryOrigin('https://factory.example.com/v1/'),'https://factory.example.com');
 assert.equal(factoryOrigin('https://factory.example.com/other'),null);
 const withLogin=new URL('https://factory.example.com');
 withLogin.username='example';
 withLogin.password='invalid';
 assert.equal(factoryOrigin(withLogin.href),null);
});

test('Breeze checks natural speech after reading substitutions and allows phonetic targets',()=>{
 const check=(text,readings=[],breaks=[],model='breeze-tts-2')=>factoryRuleValidation(readings,breaks,text,'r1',Array.from(text).length,model);
 assert.equal(factoryReadingLimit('breeze-tts-2'),90);
 assert.equal(check('a'.repeat(90)),'');
 assert.match(check('a'.repeat(91)),/上限 90/);
 assert.equal(check('甲<ins_bos>乙',[{start_char:1,end_char:10,spoken:'字',phonetic:'[z][ì]'}]),'');
 assert.match(check('甲<ins_bos>乙'),/Breeze TTS 2.*控制标记/);
 assert.match(check('甲',[{start_char:0,end_char:1,spoken:'甲<ins_bos>'}]),/希望读法.*控制标记/);
 assert.match(check('<甲>',[{start_char:1,end_char:2,spoken:'ins_bos'}]),/控制标记/);
 assert.equal(check('甲<bos>乙',[],[{end_char:2,pause_ms:100}]),'');
 assert.equal(check('甲<中文>乙 <A-B> <café> < 2 >'),'');
 assert.equal(check('甲<ins_bos>乙',[],[],'qwen3-tts'),'');
 assert.match(factoryFailureSummary({code:'breeze_context_too_long',quality:null,issue_count:0,issues:[]}),/Breeze TTS 2.*上下文/);
});

test('Factory option summary shows the inherited model default and CosyVoice reading limits',()=>{
 const inherited={speed:1,max_failed_char_percent:100};
 assert.equal(factoryOptionsSummary(optionSchema,{},inherited),'语速 1 · 质检上限 100%（沿用模型默认）');
 assert.equal(factoryOptionsSummary(optionSchema,{max_failed_char_percent:''},inherited),'语速 1 · 质检上限 100%（沿用模型默认）');
 assert.equal(factoryOptionsSummary(optionSchema,{max_failed_char_percent:'0'},inherited),'语速 1 · 质检上限 0%');
 assert.equal(factoryOptionsSummary(optionSchema,{}, {speed:1,max_failed_char_percent:0}),'语速 1 · 质检上限 0%（沿用模型默认）');
 assert.equal(factoryOptionsSummary(optionSchema,{},undefined),'语速 1 · 质检上限跟随服务设置');
 assert.equal(factoryReadingLimit('cosyvoice3'),88);
 assert.equal(factoryReadingLimit('qwen3-tts'),90);
 const text='甲'.repeat(100);
 const reading=n=>({start_char:0,end_char:1,spoken:'甲'.repeat(n)});
 assert.equal(factoryRuleValidation([reading(88)],[],text,'r1',100,'cosyvoice3'),'');
 assert.match(factoryRuleValidation([reading(89)],[],text,'r1',100,'cosyvoice3'),/不能超过 88 个字/);
 assert.equal(factoryRuleValidation([reading(90)],[],text,'r1',100,'qwen3-tts'),'');
 assert.match(factoryRuleValidation([reading(91)],[],text,'r1',100,'qwen3-tts'),/不能超过 90 个字/);
 assert.equal(factoryRuleValidation([{start_char:3,end_char:6,spoken:'kid'}],[],'录入：kid','r1',6,'qwen3-tts'),'');
 assert.equal(factoryRuleValidation([],[],'café 录入：kid','r1',11,'qwen3-tts'),'');
 assert.equal(factoryRuleValidation([],[],'a'.repeat(90),'r1',90,'qwen3-tts'),'');
 assert.match(factoryRuleValidation([],[],'a'.repeat(91),'r1',91,'qwen3-tts'),/原文第 1–91 字的连续字母或数字超过模型单次上限 90 个字/);
 assert.match(factoryRuleValidation([{start_char:0,end_char:3,spoken:'kid'}],[{end_char:4,pause_ms:100}],'录入：kid','r1',6,'qwen3-tts'),/停顿不能落在原文第 4–6 字/);
 assert.match(factoryRuleValidation([],[{end_char:2,pause_ms:100}],'第12章','r1',4,'qwen3-tts'),/停顿不能落在原文第 2–3 字的自动章节序号中间/);
 assert.match(factoryRuleValidation([{start_char:0,end_char:3,spoken:'kid'}],[{end_char:1,pause_ms:100}],'kid','r1',3,'qwen3-tts'),/停顿不能落在读音范围中间/);
 assert.equal(factoryRuleValidation([{start_char:0,end_char:1,spoken:'甲乙',phonetic:'[h][ái][z][i]'}],[],'甲','r1',1,'qwen3-tts'),'');
 assert.match(factoryRuleValidation([{start_char:0,end_char:1,spoken:'kid',phonetic:'[k][i][d]'}],[],'甲','r1',1,'qwen3-tts'),/注音提示只能替换/);
});

test('Factory job phases distinguish confirmation, publishing, completion and disposal',()=>{
 const base={id:'j',status:'running',control:null,position:null,attempts:0,attempt_no:2,chunks_done:0,chunks_total:0,chars_total:4,chars_done:0,eta_seconds:null,provider_label:'Speech Factory',updated_at_ms:2,batch_id:null};
 assert.equal(factoryJobTitle({...base,status:'queued',phase:'pending',percent:0}),'等待上传');
 assert.equal(factoryJobTitle({...base,phase:'pending',percent:0}),'正在上传');
 assert.equal(factoryJobTitle({...base,status:'retry_wait',phase:'pending',percent:0}),'等待重试');
 assert.equal(factoryJobTitle({...base,phase:'uncertain',percent:0}),'等待确认');
 assert.equal(factoryJobTitle({...base,phase:'synthesis_qa',percent:42}),'合成与质检');
 assert.equal(factoryJobTitle({...base,status:'retry_wait',phase:'ready',percent:100}),'成品待入库');
 assert.equal(factoryJobTitle({...base,status:'running',phase:'ready',percent:100}),'正在入库');
 assert.equal(factoryJobTitle({...base,status:'completed',phase:'ready',percent:100}),'已完成');
 assert.equal(factoryJobTitle({...base,status:'failed',phase:'ready',percent:100}),'生成失败');
 const running=jobPresentation({...base,phase:'synthesis_qa',percent:42});
 assert.equal(running.title,'合成与质检');
 assert.equal(running.right,'42%');
 assert.equal(running.progress,true);
 assert.notEqual(running.right,'0 / 0 块');
 const waitingStorage=jobPresentation({...base,status:'retry_wait',phase:'ready',percent:100});
 assert.equal(waitingStorage.title,'成品待入库');
 assert.equal(waitingStorage.right,'待入库');
 assert.equal(waitingStorage.progress,false);
 const synthesizing=jobPresentation({...base,status:'retry_wait',phase:'synthesis_qa',percent:42,next_attempt_at_ms:base.updated_at_ms+60000,eta_seconds:90});
 assert.equal(synthesizing.title,'合成与质检');
 assert.equal(synthesizing.right,'42%');
 assert.equal(synthesizing.progress,true);
 assert.match(synthesizing.sub,/第 2 轮/);
 assert.match(synthesizing.sub,/预计还要 2 分钟/);
 assert.equal(factoryJobSynthesizing({...base,status:'retry_wait',phase:'synthesis_qa'}),true);
 assert.equal(factoryJobSynthesizing({...base,status:'retry_wait',phase:'ready'}),false);
 const confirming=jobPresentation({...base,status:'retry_wait',phase:'uncertain',percent:0});
 assert.equal(confirming.title,'等待确认');
 assert.equal(confirming.progress,false);
 const card=renderToStaticMarkup(h(JobCard,{job:{...base,status:'retry_wait',phase:'synthesis_qa',percent:42,next_attempt_at_ms:base.updated_at_ms+60000},busy:false,act:noop}));
 assert.match(card,/合成与质检 42%/);
 assert.match(card,/本节生成进度/);
 const now=1000000;
 const reusable={...base,status:'failed',phase:'failed',percent:98,needs_disposal:false,reuse_until_ms:now+3600000,error_code:'FACTORY_QUALITY',error_message:'整节未通过质检。',failure_preview:{code:'quality_blocked',quality:{total_chars:4,failed_chars:3,failed_segments:1,failed_char_percent:75,max_failed_char_percent:80},issue_count:1,issues:[{start_char:0,end_char:3,reasons:['pace']}]}};
 assert.equal(factoryRetryDecision(reusable,now).allowed,true);
 const expired=jobPresentation({...reusable,reuse_until_ms:now-1});
 assert.match(expired.sub,/复用期限已过|期限/);
 assert.match(expired.sub,/完全重试/);
 assert.equal(factoryRetryDecision({...reusable,reuse_until_ms:now-1},now).allowed,false);
 assert.equal(factoryFullRetryAllowed({...reusable,reuse_until_ms:now-1}),true);
 assert.equal(factoryFullRetryAllowed({...reusable,status:'running'}),false);
 assert.equal(factoryFullRetryAllowed({...reusable,needs_disposal:true}),false);
 assert.equal(factoryFullRetryAllowed({...reusable,phase:'ready'}),false);
 const expiredCard=renderToStaticMarkup(h(JobCard,{job:{...reusable,reuse_until_ms:null,phase:'retired',needs_disposal:false,error_code:'FACTORY_UNAVAILABLE',error_message:'来源无法完成本次生成。'},busy:false,act:noop}));
 assert.match(expiredCard,/完全重试/);
 assert.doesNotMatch(expiredCard,/>重试</);
 assert.equal(factoryRetryDecision({...reusable,phase:'rejected',attempt_no:1,reuse_until_ms:null},now).allowed,false);
 assert.equal(factoryRetryDecision({...reusable,phase:'rejected',attempt_no:2,reuse_until_ms:null},now).allowed,true);
 const disposed=jobPresentation({...reusable,needs_disposal:true,reuse_until_ms:null,error_code:'FACTORY_OVERSIZE',error_message:'整节成品超出本站可接收的大小上限，已保留在来源，需取消后清理。'});
 assert.equal(disposed.title,'生成失败');
 assert.match(disposed.sub,/未入库/);
 assert.match(disposed.sub,/清理/);
 assert.doesNotMatch(disposed.sub,/完全重试/);
 assert.equal(factoryRetryDecision({...reusable,needs_disposal:true,reuse_until_ms:null},now).allowed,false);
 const disposedCard=renderToStaticMarkup(h(JobCard,{job:{...reusable,needs_disposal:true,reuse_until_ms:null,error_code:'FACTORY_OVERSIZE',error_message:'整节成品超出本站可接收的大小上限，已保留在来源，需取消后清理。'},busy:false,act:noop}));
 assert.doesNotMatch(disposedCard,/完全重试/);
 assert.match(disposedCard,/清理/);
 const unconfirmed=jobPresentation({...base,phase:'uncertain',percent:0,unconfirmed:true,holds_slot:true});
 assert.equal(unconfirmed.title,'等待确认');
 assert.match(unconfirmed.sub,/尚未确认.*占用|占用.*取消/);
});

test('Factory retry request maps the current attempt and control bodies differ for old sources',()=>{
 const job={id:'j',attempt_no:3,percent:10,phase:'failed'};
 assert.deepEqual(jobControlRequest(job,'retry'),{headers:{'Content-Type':'application/json'},body:'{"attempt_no":3}'});
 assert.deepEqual(jobControlRequest(job,'retry_full'),{});
 assert.deepEqual(jobControlRequest({id:'old',status:'failed'},'retry'),{});
 assert.deepEqual(jobControlRequest(job,'cancel'),{});
 assert.throws(()=>jobControlRequest({id:'j',percent:1},'retry'),/缺少当前重试轮次/);
 assert.equal(historyRetainsBeyond30Days({status:'failed',needs_disposal:true,attempt_no:1}),true);
 assert.equal(historyRetainsBeyond30Days({status:'failed',needs_disposal:false,attempt_no:1}),false);
 assert.equal(historyRetainsBeyond30Days({status:'failed',needs_disposal:true}),false);
});

test('Factory batch stage follows member states instead of inventing progress',()=>{
 const member=(status,phase)=>({id:status+phase,status,phase,control:null,attempt_no:1,percent:50,chunks_total:0,chunks_done:0,chars_total:4,chars_done:0,eta_seconds:null,provider_label:'Speech Factory',updated_at_ms:1,batch_id:'b'});
 assert.equal(factoryBatchStage([member('running','synthesis_qa')],{status:'running',active_count:1,completed:0}),'running');
 assert.equal(factoryBatchStage([member('retry_wait','synthesis_qa')],{status:'queued',active_count:1,completed:0}),'running');
 assert.equal(factoryBatchStage([member('retry_wait','ready')],{status:'queued',active_count:1,completed:0}),'publishing');
 assert.equal(factoryBatchStage([member('retry_wait','uncertain')],{status:'queued',active_count:1,completed:0}),'waiting');
 assert.equal(factoryBatchStage([member('retry_wait','pending')],{status:'queued',active_count:1,completed:0}),'queued');
 assert.equal(factoryBatchStage([member('paused','pending')],{status:'paused',active_count:1,completed:0}),'paused');
 assert.equal(factoryBatchStage([member('completed','ready')],{status:'completed',active_count:0,completed:1}),'completed');
 assert.equal(factoryBatchSynthesisPercent([member('retry_wait','synthesis_qa')]),50);
 assert.equal(factoryBatchSynthesisPercent([member('retry_wait','ready')]),null);
});

test('Factory warnings keep codepoint excerpts, UTF-16 offsets and zero-duration times exact',()=>{
 assert.equal(utf16OffsetToCodepoint('甲😀乙',0),0);
 assert.equal(utf16OffsetToCodepoint('甲😀乙',1),1);
 assert.equal(utf16OffsetToCodepoint('甲😀乙',3),2);
 assert.equal(utf16OffsetToCodepoint('甲😀乙',4),3);
 const chars=Array.from('甲😀乙丙');
 const excerpt=factoryWarningExcerpt(chars,1,2);
 assert.equal(excerpt.text,'😀');
 assert.equal(excerpt.position,'原文第 2–2 字');
 assert.equal(factoryWarningTime(0,0),'瞬时位置 0:00.00');
 assert.equal(factoryWarningTime(6520,9260),'0:06.52–0:09.26');
 assert.equal(factoryWarningTime(0,0).includes('0:00.00'),true);
 assert.equal(factoryTimeLabel(9260),'0:09.26');
 assert.deepEqual(factoryReasonLabels(['pace','tone_mismatch','pace']),['语速异常','指定读音与识别结果不符']);
 assert.equal(factoryReasonLabels(['unknown_x'])[0],'其他原因（unknown_x）');
 assert.equal(factoryFailureSummary({code:'quality_blocked',quality:{total_chars:4,failed_chars:3,failed_segments:1,failed_char_percent:75,max_failed_char_percent:80},issue_count:1,issues:[]}),'质检未通过：未通过 1 段，共 3 / 4 字（75%，上限 80%）');
});

test('Factory quality metadata and warning pages validate identity, units and ranges',()=>{
 const meta={rendition_id:'a1',revision_id:'r1',verdict:'passed_with_warnings',summary:{total_chars:4,failed_chars:3,failed_segments:1,failed_char_percent:75,max_failed_char_percent:80},warning_count:1,duration_ms:1000,samples:24000,report_parts:['timeline','quality'],offset_unit:'unicode_codepoint',utf16_unit:'utf16_code_unit',time_unit:'millisecond'};
 assert.deepEqual(factoryQualityMetaView(meta,'a1'),meta);
 for(const patch of [{rendition_id:'other'},{verdict:'passed',warning_count:1},{offset_unit:'utf16'},{summary:{...meta.summary,failed_chars:5}},{duration_ms:0},{report_parts:['other']}]){assert.throws(()=>factoryQualityMetaView({...meta,...patch},'a1'));}
 const item={ordinal:0,chunk:0,attempt:1,aligned:true,marks:0,start_char:1,end_char:2,start_utf16:1,end_utf16:3,start_ms:0,end_ms:0,chars:1,reasons:['pace'],repair_round:0,restored:null};
 const page={rendition_id:'a1',revision_id:'r1',items:[item],total:1,next_after:null,offset_unit:'unicode_codepoint',utf16_unit:'utf16_code_unit',time_unit:'millisecond'};
 assert.deepEqual(factoryWarningPageView(page,'a1','r1'),page);
 for(const patch of [{rendition_id:'a2'},{revision_id:'r2'},{items:[{...item,reasons:[]}]},{items:[{...item,start_utf16:-1}]},{next_after:'x'}]){assert.throws(()=>factoryWarningPageView({...page,...patch},'a1','r1'));}
});

test('Factory voice picker and hints explain missing transcript and constraints without silent capture',()=>{
 const render=(items,value,model= factoryModel())=>renderToStaticMarkup(h(DemoProvider,{pauseMain:noop},h(ReferenceVoicePicker,{model,items,value,onChange:noop})));
 const html=render([refVoice()],voiceId);
 assert.match(html,/3–30 秒/);
 assert.match(html,/3–5 秒/);
 assert.match(html,/逐字稿/);
 assert.match(html,/不会自动截取样音/);
 const missing=render([refVoice({transcript:'',has_transcript:false})],voiceId);
 assert.match(missing,/请先补充逐字稿/);
 assert.match(missing,/时长 0:05\.0 · 请先补充逐字稿/);
 const wrongLang=render([refVoice({language:'yue'})],voiceId);
 assert.match(wrongLang,/Factory 需要中文（普通话）参考音/);
 const long=render([refVoice({duration_ms:31000})],voiceId);
 assert.match(long,/Factory 需要 3–30 秒录音/);
 const badChars=render([refVoice({transcript:'甲<|乙'})],voiceId);
 assert.match(badChars,/逐字稿含不支持的字符/);
 for(const transcript of ['[S1]甲乙','甲<ins_bos>乙']){
  const breeze=render([refVoice({transcript})],voiceId,breezeModel());
  assert.match(breeze,/请移除逐字稿中的半角方括号或控制标记/);
  assert.match(breeze,/aria-disabled="true"/);
  assert.doesNotMatch(render([refVoice({transcript})],voiceId),/请移除逐字稿/);
 }
});

test('Factory rendition shows playable warning summary and hides legacy checks',()=>{
 const alignment={value:{status:'done',granularity:'chunk'},missing:false,error:false,submitting:false,pending:false,submissionFailed:false,completed:false,read:noop,submit:noop};
 const rendition={id:'a1',revision_id:'r1',revision_number:1,is_current_revision:true,provider_label:'Speech Factory',model_display_name:'Qwen3-TTS',voice_display_name:'我的声音',duration_ms:5000,byte_size:1000,created_at_ms:1,options:{speed:1},file_url:'/api/v1/audio/a1/file',quality_verdict:'passed_with_warnings',quality_summary:{total_chars:4,failed_chars:3,failed_segments:1,failed_char_percent:75,max_failed_char_percent:80},warning_count:2};
 const props={act:noop,canCheck:true,alignment,api:{request:async()=>({})},refresh:noop,sectionId:'s1',item:rendition,selected:true,playing:false,busy:false,play:noop,select:noop,remove:noop};
 const html=renderToStaticMarkup(h(QualityHost,{api:props.api,refresh:noop},h(RenditionItem,props)));
 assert.match(html,/可播放 · 有警告（2 处）/);
 assert.match(html,/未通过 1 段，共 3 \/ 4 字（75%，上限 80%）/);
 assert.match(html,/质检警告 2 处/);
 assert.doesNotMatch(html,/检查尖音和音色变化|检查漏读和复读|重新生成跟读字幕|暂停质检/);
 const passed=renderToStaticMarkup(h(QualityHost,{api:props.api,refresh:noop},h(RenditionItem,{...props,item:{...rendition,quality_verdict:'passed',quality_summary:{...rendition.quality_summary,failed_chars:0,failed_segments:0,failed_char_percent:0},warning_count:0}})));
 assert.match(passed,/可播放 · 质检通过/);
 assert.match(passed,/质检通过/);
});

test('warning locate keeps old-revision links separate and plays from the exact millisecond',async()=>{
 const base={bookId:'b',chapterId:'c',sectionId:'s',renditionId:'a',revisionId:'r2',startChar:1,endChar:2,startMs:0,endMs:0};
 assert.equal(warningSectionHref({...base,isCurrentRevision:true}),'/books/b/chapters/c/sections/s');
 assert.equal(warningSectionHref({...base,isCurrentRevision:false}),'/books/b/chapters/c/sections/s?revision=r2');
 let state={phase:'idle',error:'',queue:[],index:-1,rendition:null};
 const calls=[];
 const listeners=new Set();
 const player={
  snapshot:()=>state,
  subscribe:fn=>{listeners.add(fn);return()=>listeners.delete(fn);},
  async start(bookId,sectionId,renditionId){calls.push(['start',bookId,sectionId,renditionId]);state={phase:'ready',error:'',queue:[{id:sectionId}],index:0,rendition:{id:renditionId}};for(const fn of listeners)fn();},
  seek(seconds){calls.push(['seek',seconds]);},
  async play(){calls.push(['play']);state={...state,phase:'playing'};for(const fn of listeners)fn();},
 };
 await playRenditionAt(player,'b','s','a',6520);
 assert.deepEqual(calls,[['start','b','s','a'],['seek',6.52],['play']]);
 calls.length=0;
 await playRenditionAt(player,'b','s','a',0);
 assert.equal(calls.some(c=>c[0]==='seek'&&c[1]===0),true);
 await assert.rejects(playRenditionAt({snapshot:()=>({phase:'paused',error:'音频读取失败',queue:[],index:-1,rendition:null}),subscribe:()=>noop,start:async()=>{},seek:noop,play:async()=>{}},'b','s','a',0),/音频读取失败/);
 if(currentWarningLocate())clearWarningLocate();
});

test('Factory quality sheet loads warnings on demand, paginates and locates frozen-revision text',async t=>{
 const calls=[],warningsCalls=[];
 const meta={rendition_id:'a1',revision_id:'r1',verdict:'passed_with_warnings',summary:{total_chars:5,failed_chars:2,failed_segments:2,failed_char_percent:40,max_failed_char_percent:80},warning_count:3,duration_ms:5000,samples:120000,report_parts:['timeline','quality'],offset_unit:'unicode_codepoint',utf16_unit:'utf16_code_unit',time_unit:'millisecond'};
 const detail={id:'s1',book_id:'b1',chapter_id:'c1',title:'节',position:0,version:1,book_title:'书',chapter_title:'章',current_revision:{id:'r1',number:1,char_count:5,origin:'paste',created_at_ms:1},prev:null,next:null};
 const item1={ordinal:0,chunk:0,attempt:1,aligned:true,marks:0,start_char:1,end_char:2,start_utf16:1,end_utf16:3,start_ms:0,end_ms:0,chars:1,reasons:['pace'],repair_round:0,restored:null};
 const item2={...item1,ordinal:1,start_char:0,end_char:1,start_utf16:0,end_utf16:1,start_ms:1000,end_ms:1500,reasons:['tone_mismatch']};
 const item3={...item1,ordinal:2,start_char:3,end_char:4,start_utf16:4,end_utf16:5,start_ms:2000,end_ms:2500,reasons:['signal']};
 const api={async request(path,options={}){
  calls.push({path,options});
  if(path==='/audio/{id}/quality')return meta;
  if(path==='/sections/{id}')return detail;
  if(path==='/sections/{id}/text')return {revision_id:'r1',number:1,char_count:5,text:'甲😀乙丙丁'};
  if(path==='/audio/{id}/quality/warnings'){
   warningsCalls.push(options);
   const after=options.query?.after;
   return after
    ?{rendition_id:'a1',revision_id:'r1',items:[item3],total:3,next_after:null,offset_unit:'unicode_codepoint',utf16_unit:'utf16_code_unit',time_unit:'millisecond'}
    :{rendition_id:'a1',revision_id:'r1',items:[item1,item2],total:3,next_after:1,offset_unit:'unicode_codepoint',utf16_unit:'utf16_code_unit',time_unit:'millisecond'};
  }
  throw Error('unexpected '+path);
 }};
 let tree;
 await act(async()=>{tree=create(h(QualityHost,{api,refresh:noop},h(FactoryQualityLink,{target:{renditionId:'a1',sectionId:'s1',title:'我的声音 · 第 1 版',verdict:'passed_with_warnings',warningCount:3}})));});
 t.after(async()=>{await act(async()=>tree.unmount());});
 assert.equal(warningsCalls.length,0);
 const link=buttons(tree.root).find(b=>/查看质检与警告/.test(b.props['aria-label']??''));
 assert.ok(link);
 await act(async()=>link.props.onClick());await settle();
 let text=textOf(tree.toJSON());
 assert.match(text,/可播放 · 有警告/);
 assert.match(text,/未通过 2 段，共 2 \/ 5 字（40%，上限 80%）/);
 assert.match(text,/加载警告列表/);
 assert.equal(warningsCalls.length,0);
 await act(async()=>buttonByText(tree.root,'加载警告列表').props.onClick());await settle();
 assert.equal(warningsCalls.length,1);
 text=textOf(tree.toJSON());
 assert.match(text,/「😀」/);
 assert.match(text,/原文第 2–2 字/);
 assert.match(text,/瞬时位置 0:00\.00/);
 assert.match(text,/语速异常/);
 assert.match(text,/加载更多（还有 1 处）/);
 await act(async()=>buttonByText(tree.root,'加载更多（还有 1 处）').props.onClick());await settle();
 assert.equal(warningsCalls.length,2);
 assert.equal(warningsCalls[1].query.after,'1');
 text=textOf(tree.toJSON());
 assert.match(text,/原文第 4–4 字/);
 assert.doesNotMatch(text,/加载更多（/);
 assert.deepEqual(calls.filter(c=>c.path==='/jobs/quality-policy'),[]);
});

async function selectFactoryVoice(tree,model=factoryModel(),voice=refVoice()){
 const personal=()=>tree.root.findAll(n=>n.type==='input'&&n.props.type==='radio'&&n.props.value==='personal')[0];
 assert.ok(personal(),'personal source control rendered');
 await act(async()=>personal().props.onChange());await settle();
 const modelSelect=()=>tree.root.findAll(n=>n.type==='select').find(s=>s.findAll(n=>n.type==='option').some(o=>o.props.value===model.model_id));
 assert.ok(modelSelect(),'factory model option rendered');
 await act(async()=>modelSelect().props.onChange({target:{value:model.model_id}}));await settle();
 const voiceRadio=()=>tree.root.findAll(n=>n.type==='input'&&n.props.type==='radio'&&n.props.name==='reference-voice'&&n.props.value===voice.id)[0];
 assert.ok(voiceRadio(),'reference voice radio rendered');
 await act(async()=>voiceRadio().props.onChange());await settle();
}

async function factoryGenerateSheet(extra={}){
 const calls=[];
 const model=extra.model??factoryModel();
 const voice=extra.voice??refVoice();
 const state={model,voice,defaults:null,text:extra.text??'甲乙丙丁',revision:extra.revision??'rev1',failGenerate:null,textResponse:null};
 const api={async request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers,query:options.query});
  if(path==='/books/{id}/tts-defaults')return state.defaults;
  if(path==='/tts/presets')return {items:[]};
  if(path==='/tts/clone-models')return {items:[state.model]};
  if(path==='/reference-voices')return {items:[state.voice]};
  if(path==='/speech-workflow')return disabledFlow;
  if(path==='/jobs/quality-policy')return {version:1,recipient:null};
  if(path==='/sections/{id}/text')return state.textResponse??{revision_id:state.revision,number:1,char_count:Array.from(state.text).length,text:state.text};
  if(path.endsWith('/generate')){if(state.failGenerate)throw state.failGenerate;return {id:'job-factory'};}
  throw Error('unexpected '+path);
 }};
 let tree;
 await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},h(GenerateSheet,{api,sectionId:'s1',bookId:'b1',title:'节',revision:state.revision,revisionText:state.text,revisionNumber:1,onClose:noop,onQueued:noop})));});
 await settle();
 await selectFactoryVoice(tree,model,voice);
 return {tree,calls,state};
}
const optionInput=(root,field)=>root.findAll(n=>n.type==='input'&&n.props?.['data-field']===field)[0];
const submitGenerate=async tree=>{await act(async()=>buttonByText(tree.root,'加入生成队列').props.onClick());await settle();};
const setOption=async(tree,field,value)=>{const input=optionInput(tree.root,field);assert.ok(input,`option ${field} rendered`);await act(async()=>input.props.onChange({target:{value}}));};

test('Factory single sheet submits options with revision, explicit zero and no planner/quality/default writes',async t=>{
 const {tree,calls}=await factoryGenerateSheet();t.after(async()=>{await act(async()=>tree.unmount());});
 const text=textOf(tree.toJSON());
 assert.match(text,/模型参数/);
 assert.doesNotMatch(text,/设为本书默认/);
 await setOption(tree,'max_failed_char_percent','0');
 await submitGenerate(tree);
 const generated=calls.find(c=>c.path.endsWith('/generate'));
 assert.ok(generated,'generate submitted');
 const body=JSON.parse(generated.body);
 assert.deepEqual(body,{model_id:'fm',reference_voice_id:voiceId,options:{speed:1,max_failed_char_percent:0},revision_id:'rev1'});
 assert.equal(generated.headers['X-Reference-Version'],'3');
 assert.equal(generated.headers['X-TTS-Planner'],undefined);
 assert.equal(generated.headers['X-Quality-External-STT-And-Charges-Consent'],undefined);
 assert.ok(generated.headers['Idempotency-Key']);
 assert.equal(calls.some(c=>c.method==='PUT'),false);
 assert.equal(calls.some(c=>c.path==='/jobs/quality-policy'),false);
 assert.equal(calls.some(c=>c.path==='/speech-workflow'),false);
});

test('Breeze selection submits its catalog ID and shows the short-reference recommendation',async t=>{
 const {tree,calls}=await factoryGenerateSheet({model:breezeModel()});
 t.after(async()=>{await act(async()=>tree.unmount());});
 const text=textOf(tree.toJSON());
 assert.match(text,/Breeze TTS 2/);
 assert.match(text,/5–8 秒/);
 assert.match(text,/注音提示用于质检/);
 assert.doesNotMatch(text,/3–5 秒/);
 await submitGenerate(tree);
 const body=JSON.parse(calls.find(c=>c.path.endsWith('/generate')).body);
 assert.deepEqual(body,{model_id:'m-breeze',reference_voice_id:voiceId,options:{speed:1},revision_id:'rev1'});
});

test('Breeze allows replacing multiple reserved markers one by one before submitting',async t=>{
 const {tree,calls}=await factoryGenerateSheet({model:breezeModel(),text:'甲<a>乙<b>'});
 t.after(async()=>{await act(async()=>tree.unmount());});
 const submit=()=>buttonByText(tree.root,'加入生成队列');
 const rules=tree.root.find(n=>n.type==='details'&&String(n.props.className??'').includes('factory-rules'));
 await act(async()=>rules.props.onToggle({currentTarget:{open:true}}));await settle();
 const readings=[{start_char:1,end_char:4,spoken:'一'},{start_char:5,end_char:8,spoken:'二'}];
 for(const {start_char,end_char,spoken} of readings){
  assert.ok(submit().props.disabled);
  assert.match(textOf(tree.toJSON()),/Breeze TTS 2 不支持朗读/);
  const source=tree.root.find(n=>n.props?.id==='factory-rules-source');
  await act(async()=>source.props.onSelect({currentTarget:{selectionStart:start_char,selectionEnd:end_char}}));
  const input=tree.root.find(n=>n.props?.id==='factory-reading-spoken');
  await act(async()=>input.props.onChange({target:{value:spoken}}));
  await act(async()=>buttonByText(tree.root,'添加读音').props.onClick());await settle();
 }
 assert.equal(submit().props.disabled,false);
 await submitGenerate(tree);
 assert.deepEqual(JSON.parse(calls.find(c=>c.path.endsWith('/generate')).body).readings,readings);
});

test('Factory single sheet omits an empty percentage and honors the admin speed default',async t=>{
 const {tree,calls}=await factoryGenerateSheet({model:factoryModel({default_options:{speed:1.15}})});
 t.after(async()=>{await act(async()=>tree.unmount());});
 const speed=optionInput(tree.root,'speed');
 assert.equal(String(speed.props.value),'1.15');
 assert.equal(optionInput(tree.root,'max_failed_char_percent').props.value,'');
 await submitGenerate(tree);
 const body=JSON.parse(calls.find(c=>c.path.endsWith('/generate')).body);
 assert.deepEqual(body.options,{speed:1.15});
 assert.equal('max_failed_char_percent' in body.options,false);
});

test('Factory sheet shows clearing an admin threshold inherits that value and CosyVoice limits readings to 88',async t=>{
 const model=factoryModel({model_key:'cosyvoice3',default_options:{speed:1,max_failed_char_percent:100}});
 const {tree,calls}=await factoryGenerateSheet({model,text:'甲乙丙丁'});
 t.after(async()=>{await act(async()=>tree.unmount());});
 assert.equal(optionInput(tree.root,'max_failed_char_percent').props.value,'100');
 let initialText=textOf(tree.toJSON());
 assert.match(initialText,/质检上限 100%/);
 assert.match(initialText,/未通过质检字数上限（%）/);
 assert.doesNotMatch(initialText,/留空采用服务设置/);
 await setOption(tree,'max_failed_char_percent','');
 assert.equal(optionInput(tree.root,'max_failed_char_percent').props.value,'');
 let text=textOf(tree.toJSON());
 assert.match(text,/质检上限 100%（沿用模型默认）/);
 assert.doesNotMatch(text,/跟随服务设置/);
 assert.doesNotMatch(text,/留空采用服务设置/);
 assert.match(optionInput(tree.root,'max_failed_char_percent').props.placeholder,/沿用模型默认 100%/);
 const rules=tree.root.findAll(n=>n.type==='details'&&String(n.props.className??'').includes('factory-rules'))[0];
 await act(async()=>rules.props.onToggle({currentTarget:{open:true}}));await settle();
 assert.equal(tree.root.find(n=>n.props?.id==='factory-reading-spoken').props.maxLength,88);
 assert.match(textOf(tree.toJSON()),/单条最多 88 字/);
 await submitGenerate(tree);
 const body=JSON.parse(calls.find(c=>c.path.endsWith('/generate')).body);
 assert.deepEqual(body.options,{speed:1});
});

test('Factory single sheet adds reader-selected readings and pauses with codepoint positions',async t=>{
 const {tree,calls}=await factoryGenerateSheet({text:'甲乙丙丁'});
 t.after(async()=>{await act(async()=>tree.unmount());});
 const rules=tree.root.findAll(n=>n.type==='details'&&String(n.props.className??'').includes('factory-rules'))[0];
 assert.ok(rules);
 await act(async()=>rules.props.onToggle({currentTarget:{open:true}}));await settle();
 const sourceArea=tree.root.find(n=>n.props?.id==='factory-rules-source');
 await act(async()=>sourceArea.props.onSelect({currentTarget:{selectionStart:0,selectionEnd:2}}));
 const spoken=tree.root.find(n=>n.props?.id==='factory-reading-spoken');
 await act(async()=>spoken.props.onChange({target:{value:'甲乙'}}));
 await act(async()=>buttonByText(tree.root,'添加读音').props.onClick());await settle();
 assert.match(textOf(tree.toJSON()),/原文第 1–2 字/);
 await act(async()=>sourceArea.props.onSelect({currentTarget:{selectionStart:2,selectionEnd:2}}));
 await act(async()=>buttonByText(tree.root,'添加停顿').props.onClick());await settle();
 assert.match(textOf(tree.toJSON()),/原文第 2 字之后/);
 await submitGenerate(tree);
 const body=JSON.parse(calls.find(c=>c.path.endsWith('/generate')).body);
 assert.deepEqual(body,{model_id:'fm',reference_voice_id:voiceId,options:{speed:1},revision_id:'rev1',readings:[{start_char:0,end_char:2,spoken:'甲乙'}],breaks:[{end_char:2,pause_ms:300}]});
});

test('Factory single sheet reuses its idempotency key after an unconfirmed write',async t=>{
 const {tree,calls,state}=await factoryGenerateSheet();t.after(async()=>{await act(async()=>tree.unmount());});
 state.failGenerate=new ApiError('network','未收到响应。');
 await submitGenerate(tree);
 assert.match(textOf(tree.toJSON()),/入队结果尚未确认/);
 state.failGenerate=null;
 const retry=buttonByText(tree.root,'重试确认入队');
 assert.ok(retry);
 await act(async()=>retry.props.onClick());await settle();
 const generated=calls.filter(c=>c.path.endsWith('/generate'));
 assert.equal(generated.length,2);
 assert.equal(generated[0].headers['Idempotency-Key'],generated[1].headers['Idempotency-Key']);
 assert.equal(generated[0].body,generated[1].body);
});

test('Factory single sheet reports a 412 version conflict and reloads current text explicitly',async t=>{
 const {tree,calls,state}=await factoryGenerateSheet();t.after(async()=>{await act(async()=>tree.unmount());});
 state.failGenerate=new ApiError('http','正文版本已过期',412,'VERSION_MISMATCH');
 state.textResponse={revision_id:'rev2',number:2,char_count:4,text:'戊己庚辛'};
 await submitGenerate(tree);
 let text=textOf(tree.toJSON());
 assert.match(text,/正文或声音版本已更新/);
 const refresh=buttonByText(tree.root,'重新读取正文与声音');
 assert.ok(refresh);
 await act(async()=>refresh.props.onClick());await settle();
 const textRequests=calls.filter(c=>c.path==='/sections/{id}/text');
 assert.ok(textRequests.some(c=>c.query===undefined));
 assert.match(textOf(tree.toJSON()),/本次按第 2 版正文提交/);
 assert.equal(calls.some(c=>c.path==='/tts/clone-models'),true);
});

test('Factory diagnostics parse whitelisted fields without reflecting arbitrary upstream text',async()=>{
 const session=new SessionContext();session.setCsrf('synthetic');
 const errorBody=(diagnostic,message='upstream 录入：kid 测试逐字稿')=>new Response(JSON.stringify({error:{code:'FACTORY_SECTION_INVALID',message,diagnostic}}),{status:422,headers:{'content-type':'application/json'}});
 const api=(diagnostic)=>createApiClient(session,'https://localhost',async()=>errorBody(diagnostic));
 await assert.rejects(api({kind:'text_control_character',field:'text',start_char:43,end_char:44,section_id:'sec-1',revision_id:'rev-1'}).request('/sections/{id}/generate',{method:'POST',pathParams:{id:'sec-1'}}),e=>{
   assert.equal(e.code,'FACTORY_SECTION_INVALID');
   assert.equal(e.message,'第 44–44 字：正文包含不可见的控制字符。请删除该位置字符后重试。');
   assert.equal(e.message.includes('upstream')||e.message.includes('kid'),false);
   assert.equal(e.detail,undefined);
   assert.deepEqual(e.diagnostic,{kind:'text_control_character',field:'text',start_char:43,end_char:44,section_id:'sec-1',revision_id:'rev-1'});
   return true;
 });
 for(const diagnostic of [null,{kind:'unknown',field:'text'},{kind:'text_control_character',field:'evil'}]){
   await assert.rejects(api(diagnostic).request('/sections/{id}/generate',{method:'POST',pathParams:{id:'sec-1'}}),e=>{
     assert.equal(e.message,'本节内容不符合整节生成要求，请按位置提示修改后重试。');
     assert.equal(e.diagnostic,undefined);
     assert.equal(e.message.includes('upstream')||e.message.includes('kid'),false);
     return true;
   });
 }
 await assert.rejects(api({kind:'reading_phonetic_format',field:'readings',start_char:0,end_char:-1,reading_index:0,section_id:'bad id'}).request('/sections/{id}/generate',{method:'POST',pathParams:{id:'sec-1'}}),e=>{
   assert.equal(e.diagnostic.reading_index,0);
   assert.equal(e.diagnostic.section_id,undefined);
   assert.match(e.message,/第 1–1 字 · 第 1 条读音：注音提示只能替换“希望读作”中的汉字，其余字符需与“希望读作”一致/);
   return true;
 });
 const ref=createApiClient(session,'https://localhost',async()=>new Response(JSON.stringify({error:{code:'REFERENCE_VOICE_INELIGIBLE',message:'upstream 逐字稿正文',diagnostic:{kind:'reference_control_character',field:'reference_text',start_char:2,end_char:3}}}),{status:422,headers:{'content-type':'application/json'}}));
 await assert.rejects(ref.request('/sections/{id}/generate',{method:'POST',pathParams:{id:'s'}}),e=>{
   assert.equal(e.code,'REFERENCE_VOICE_INELIGIBLE');
   assert.equal(e.message,'逐字稿第 3–3 字：参考声音的逐字稿包含不可见的控制字符。请删除该位置字符后重试。');
   assert.equal(e.message.includes('逐字稿正文'),false);
   assert.equal(e.detail,undefined);
   return true;
 });
 assert.equal(factoryDiagnosticMessage({kind:'reading_too_long',field:'text',start_char:5,end_char:8}),'第 6–8 字：连续字母、数字或单条读音超过模型单次上限。请在原文中用空格或标点分隔，或把读音改短后重试。');
 assert.equal(factoryDiagnosticLocation({kind:'reading_too_long',field:'text',start_char:1,end_char:3},'甲😀kid').position,'原文第 2–3 字');
 assert.equal(factoryDiagnosticMessage({kind:'break_inside_word',field:'breaks',start_char:3,end_char:6,break_index:0}),'第 4–6 字 · 第 1 处停顿：停顿不能落在连续的字母或数字中间。请把停顿移到该词或数字串之外。');
});

test('Factory single sheet locates rejected text and keeps voice and options without forced readings',async t=>{
 const {tree,calls,state}=await factoryGenerateSheet({text:'甲乙录入：kid，USB 2026 A.I. Qwen3-TTS 6:05 😀 第1章'});
 t.after(async()=>{await act(async()=>tree.unmount());});
 assert.match(textOf(tree.toJSON()),/英文单词、缩写、品牌、数字和时间日期会按原文直接朗读/);
 await setOption(tree,'max_failed_char_percent','5');
 const failed=new ApiError('http','请检查输入内容。',422,'FACTORY_SECTION_INVALID');
 failed.diagnostic={kind:'reading_too_long',field:'text',start_char:5,end_char:8,section_id:'s1',revision_id:'rev1'};
 state.failGenerate=failed;
 await submitGenerate(tree);
 let text=textOf(tree.toJSON());
 assert.match(text,/第 6–8 字：连续字母、数字或单条读音超过模型单次上限/);
 assert.match(text,/用空格或标点分隔/);
 assert.doesNotMatch(text,/请检查输入内容/);
 const rules=tree.root.findAll(n=>n.type==='details'&&String(n.props.className??'').includes('factory-rules'))[0];
 assert.equal(rules.props.open,true);
 assert.match(textOf(rules),/原文第 6–8 字/);
 assert.match(textOf(rules),/kid/);
 assert.equal(optionInput(tree.root,'max_failed_char_percent').props.value,'5');
 const voice=tree.root.findAll(n=>n.type==='input'&&n.props.type==='radio'&&n.props.value===voiceId)[0];
 assert.equal(voice.props.checked,true);
 // A reading rejection still renders its specific reading index and range.
 await setOption(tree,'max_failed_char_percent','6');
 const reading=new ApiError('http','请检查输入内容。',422,'FACTORY_SECTION_INVALID');
 reading.diagnostic={kind:'reading_phonetic_format',field:'readings',start_char:0,end_char:2,reading_index:0,section_id:'s1',revision_id:'rev1'};
 state.failGenerate=reading;
 await submitGenerate(tree);
 text=textOf(tree.toJSON());
 assert.match(text,/第 1–2 字 · 第 1 条读音：注音提示只能替换“希望读作”中的汉字，其余字符需与“希望读作”一致/);
 assert.doesNotMatch(text,/请检查输入内容/);
});

test('Factory single mixed text submits unchanged revision without readings or forced options',async t=>{
 const {tree,calls}=await factoryGenerateSheet({text:'录入：kid，USB 2026 A.I. Qwen3-TTS 6:05 😀 第1章'});
 t.after(async()=>{await act(async()=>tree.unmount());});
 await submitGenerate(tree);
 const generated=calls.find(c=>c.path.endsWith('/generate'));
 assert.ok(generated);
 const body=JSON.parse(generated.body);
 assert.deepEqual(body,{model_id:'fm',reference_voice_id:voiceId,options:{speed:1},revision_id:'rev1'});
 assert.equal('readings' in body,false);
 assert.equal('breaks' in body,false);
});

test('Factory batch preview identifies rejected section, locates local excerpt and preserves choices',async t=>{
 const calls=[];
 const state={model:factoryModel(),voice:refVoice()};
 const book={id:'b1',title:'混排书',version:1,chapters:[{id:'c1',title:'第一章',version:1,sections:[{id:'s1',title:'晨读',version:1,char_count:4},{id:'s2',title:'混排节',version:1,char_count:17}]}]};
 const text='甲乙录入：kid，USB 2026';
 const api={async request(path,options={}){
   calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers,query:options.query,pathParams:options.pathParams});
   if(path==='/books/{id}/tts-defaults')return null;
   if(path==='/tts/presets')return {items:[]};
   if(path==='/tts/clone-models')return {items:[state.model]};
   if(path==='/reference-voices')return {items:[state.voice]};
   if(path==='/speech-workflow')return disabledFlow;
   if(path==='/jobs/quality-policy')return {version:1,recipient:null};
   if(path==='/books/{id}/generate-batch/preview'){
     const error=new ApiError('http','请检查输入内容。',422,'FACTORY_SECTION_INVALID');
     error.diagnostic={kind:'reading_too_long',field:'text',start_char:5,end_char:8,section_id:'s2',revision_id:'rev2'};
     throw error;
   }
   if(path==='/sections/{id}/text')return {revision_id:'rev2',number:1,char_count:Array.from(text).length,text};
   throw Error('unexpected '+path);
 }};
 let tree;
 await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},h(BatchGenerateSheet,{api,book,initialScope:{kind:'book'},selectedIds:[],onReselect:noop,onClose:noop,onQueued:noop})));});
 t.after(async()=>{await act(async()=>tree.unmount());});
 await selectFactoryVoice(tree,state.model,state.voice);
 const waitPreview=async()=>{await act(async()=>{await new Promise(r=>setTimeout(r,360));});await settle();};
 await waitPreview();
 let textView=textOf(tree.toJSON());
 assert.match(textView,/第一章 · 混排节/);
 assert.match(textOf(tree.root.find(n=>n.props.className==='bt-summary warn')),/第一章 · 混排节/);
 assert.match(textView,/第 6–8 字：连续字母、数字或单条读音超过模型单次上限/);
 assert.match(textView,/用空格或标点分隔/);
 assert.match(textView,/kid/);
 assert.doesNotMatch(textView,/请检查输入内容/);
 const textCalls=calls.filter(c=>c.path==='/sections/{id}/text');
 assert.ok(textCalls.some(c=>c.pathParams?.id==='s2'&&c.query?.revision_id==='rev2'));
 await setOption(tree,'max_failed_char_percent','0');
 await waitPreview();
 assert.equal(optionInput(tree.root,'max_failed_char_percent').props.value,'0');
 const voice=tree.root.findAll(n=>n.type==='input'&&n.props.type==='radio'&&n.props.name==='reference-voice'&&n.props.value===voiceId)[0];
 assert.equal(voice.props.checked,true);
 assert.equal(tree.root.findAll(n=>n.type==='select').find(s=>s.findAll(n=>n.type==='option').some(o=>o.props.value===state.model.model_id)).props.value,state.model.model_id);
 assert.equal(calls.filter(c=>c.path==='/tts/clone-models').length,1);
});

test('Factory batch preview tracks changed options and submits only after a fresh preview',async t=>{
 const calls=[];
 const state={model:factoryModel(),voice:refVoice(),defaults:null};
 const api={async request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers});
  if(path==='/books/{id}/tts-defaults')return state.defaults;
  if(path==='/tts/presets')return {items:[]};
  if(path==='/tts/clone-models')return {items:[state.model]};
  if(path==='/reference-voices')return {items:[state.voice]};
  if(path==='/speech-workflow')return disabledFlow;
  if(path==='/jobs/quality-policy')return {version:1,recipient:null};
  if(path.endsWith('/generate-batch/preview'))return {will_queue:1,skipped:0,already_queued:0,total_chars:4,eta_seconds:null};
  if(path.endsWith('/generate-batch'))return {batch_id:'batch-f',queued:1,skipped:0,already_queued:0};
  throw Error('unexpected '+path);
 }};
 const book={id:'b1',title:'书',version:1,chapters:[{id:'c1',title:'章',version:1,sections:[{id:'s1',title:'节',version:1,char_count:4}]}]};
 let tree;
 await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},h(BatchGenerateSheet,{api,book,initialScope:{kind:'book'},selectedIds:[],onReselect:noop,onClose:noop,onQueued:noop})));});
 t.after(async()=>{await act(async()=>tree.unmount());});
 await selectFactoryVoice(tree,state.model,state.voice);
 const waitPreview=async()=>{await act(async()=>{await new Promise(r=>setTimeout(r,360));});await settle();};
 await waitPreview();
 let previews=calls.filter(c=>c.path.endsWith('/generate-batch/preview'));
 assert.equal(previews.length,1);
 assert.deepEqual(JSON.parse(previews[0].body).options,{speed:1});
 assert.match(textOf(tree.toJSON()),/这个来源还没有速度数据/);
 await setOption(tree,'max_failed_char_percent','0');
 await waitPreview();
 previews=calls.filter(c=>c.path.endsWith('/generate-batch/preview'));
 assert.equal(previews.length,2);
 assert.deepEqual(JSON.parse(previews[1].body).options,{speed:1,max_failed_char_percent:0});
 await act(async()=>buttonByText(tree.root,'加入生成队列').props.onClick());await settle();
 const submitted=calls.find(c=>c.path.endsWith('/generate-batch'));
 assert.ok(submitted);
 assert.deepEqual(JSON.parse(submitted.body).options,{speed:1,max_failed_char_percent:0});
 assert.equal(submitted.headers['X-Reference-Version'],'3');
 assert.ok(submitted.headers['Idempotency-Key']);
 assert.equal(submitted.headers['X-TTS-Planner'],undefined);
 assert.equal(submitted.headers['X-Quality-External-STT-And-Charges-Consent'],undefined);
 assert.equal(calls.some(c=>c.path==='/jobs/quality-policy'),false);
 assert.equal(calls.some(c=>c.path==='/speech-workflow'),false);
});

test('Factory batch allows over 2000 sections with auto-split notice and submits once',async t=>{
 const calls=[];
 let queuedResult=null;
 const state={model:factoryModel(),voice:refVoice(),defaults:null};
 const api={async request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers});
  if(path==='/books/{id}/tts-defaults')return state.defaults;
  if(path==='/tts/presets')return {items:[]};
  if(path==='/tts/clone-models')return {items:[state.model]};
  if(path==='/reference-voices')return {items:[state.voice]};
  if(path==='/speech-workflow')return disabledFlow;
  if(path==='/jobs/quality-policy')return {version:1,recipient:null};
  if(path.endsWith('/generate-batch/preview'))return {will_queue:2163,skipped:0,already_queued:0,total_chars:4326000,eta_seconds:7200};
  if(path.endsWith('/generate-batch'))return {batch_id:'batch-2163',queued:2163,skipped:0,already_queued:0,chunks:2};
  throw Error('unexpected '+path);
 }};
 const book={id:'b1',title:'整本大书',version:1,chapters:[{id:'c1',title:'章',version:1,sections:[{id:'s1',title:'节',version:1,char_count:2000}]}]};
 let tree;
 await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},h(BatchGenerateSheet,{api,book,initialScope:{kind:'book'},selectedIds:[],onReselect:noop,onClose:noop,onQueued:r=>{queuedResult=r;}})));});
 t.after(async()=>{await act(async()=>tree.unmount());});
 await selectFactoryVoice(tree,state.model,state.voice);
 await act(async()=>{await new Promise(r=>setTimeout(r,360));});await settle();
 const summary=textOf(tree.toJSON());
 assert.match(summary,/将为 2163 节排队（自动分 2 批写入，每批最多 2,000 节）/);
 assert.doesNotMatch(summary,/一次最多 2,000 节，这次有/);
 const submitButton=buttonByText(tree.root,'加入生成队列');
 assert.ok(submitButton);
 assert.equal(submitButton.props.disabled,false);
 await act(async()=>submitButton.props.onClick());await settle();
 assert.deepEqual(queuedResult,{batch_id:'batch-2163',queued:2163,skipped:0,already_queued:0,chunks:2});
 assert.equal(calls.filter(c=>c.path.endsWith('/generate-batch')).length,1);
});

test('Batch submission reuses an uncertain key then rotates it after a persisted partial error',async t=>{
 const model=factoryModel(),voice=refVoice(),keys=[],queued=[];
 const session=new SessionContext();session.setCsrf('synthetic');
 const submit=createApiClient(session,'https://localhost',async(_url,init)=>{
  keys.push(init.headers.get('Idempotency-Key'));
  if(keys.length===1)throw new Error('connection lost');
  if(keys.length===2)return Response.json({error:{code:'FACTORY_SECTION_INVALID',batch_id:'partial-2163',
   diagnostic:{kind:'text_control_character',field:'text',start_char:1,end_char:2}}},{status:422});
  return Response.json({batch_id:'remaining',queued:163,skipped:0,already_queued:2000,chunks:1},{status:201});
 });
 const api={async request(path,options={}){
  if(path==='/books/{id}/tts-defaults')return null;
  if(path==='/tts/presets')return {items:[]};
  if(path==='/tts/clone-models')return {items:[model]};
  if(path==='/reference-voices')return {items:[voice]};
  if(path.endsWith('/generate-batch/preview'))return {will_queue:keys.length?163:2163,skipped:0,already_queued:keys.length?2000:0,total_chars:4326,eta_seconds:null};
  if(path.endsWith('/generate-batch'))return submit.request(path,options);
  throw Error('unexpected '+path);
 }};
 const book={id:'b1',title:'整本大书',version:1,chapters:[{id:'c1',title:'章',version:1,sections:[{id:'s1',title:'节',version:1,char_count:2}]}]};
 let tree;
 await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},h(BatchGenerateSheet,{api,book,initialScope:{kind:'book'},selectedIds:[],onReselect:noop,onClose:noop,onQueued:r=>queued.push(r)})));});
 t.after(async()=>{await act(async()=>tree.unmount());});
 await selectFactoryVoice(tree,model,voice);
 const preview=async()=>{await act(async()=>{await new Promise(r=>setTimeout(r,380));});await settle();};
 const click=async label=>{const button=buttonByText(tree.root,label);assert.ok(button,label);assert.equal(button.props.disabled,false);await act(async()=>button.props.onClick());await settle();};
 await preview();
 await click('加入生成队列');
 assert.match(textOf(tree.toJSON()),/入队结果尚未确认/);
 await click('重试确认入队');
 assert.ok(keys[0]);
 assert.equal(keys[1],keys[0]);
 await preview();
 assert.match(textOf(tree.toJSON()),/部分任务已加入生成队列.*partial-2163.*再次提交会新建批次/);
 assert.match(textOf(tree.toJSON()),/将为 163 节排队/);
 assert.equal(keys.length,2);
 assert.deepEqual(queued,[]);
 await click('加入生成队列');
 assert.ok(keys[2]);
 assert.notEqual(keys[2],keys[1]);
 assert.deepEqual(queued.map(r=>r.batch_id),['remaining']);
});

test('Ended BatchGroup and failed QueueHistory expose whole-batch retry controls',async()=>{
 const {BatchGroup}=await import('../src/pages/queue/BatchGroup.tsx');
 const {QueueHistory}=await import('../src/pages/queue/QueueHistory.tsx');
 const {PlayerProvider}=await import('../src/features/player/PlayerProvider.tsx');
 const {PreferencesProvider}=await import('../src/features/reading/PreferencesProvider.tsx');
 const prevDocEl=globalThis.document.documentElement;
 const prevQS=globalThis.document.querySelector;
 const prevWin=globalThis.window;
 globalThis.document.documentElement={dataset:{}};
 globalThis.document.querySelector=()=>null;
 globalThis.window={addEventListener:noop,removeEventListener:noop,dispatchEvent:noop,matchMedia:()=>({matches:false,addEventListener:noop,removeEventListener:noop})};
 try{
  const fakeApi={request:async()=>null,requestWithMeta:async()=>({body:{theme:'light',font_size:18,line_height:1.8,content_width:'medium',playback_rate:1,sleep_timer_minutes:null},etag:'"1"',status:200,headers:new Headers()})};
  const mockAudio=()=>({addEventListener:noop,removeEventListener:noop,pause:noop,load:noop,play:async()=>{},currentTime:0,playbackRate:1,duration:0,paused:true,readyState:0,src:'',dataset:{},removeAttribute:noop,getAttribute:()=>null});
  const renderOpts={createNodeMock:el=>el.type==='audio'?mockAudio():null};
  const wrap=node=>h(PreferencesProvider,{api:fakeApi,actor:'u1'},h(PlayerProvider,{api:fakeApi},node));
  const failedReusable={id:'j1',kind:'section',status:'failed',control:null,batch_id:'b1',book_id:'bk1',book_title:'测试书',book_cover_url:null,chapter_id:'ch1',chapter_title:'第一章',section_id:'s1',section_title:'第一节',revision_number:1,provider_id:'p1',provider_label:'Speech Factory',model_display_name:'Qwen3-TTS',voice_display_name:'我的声音',preset_id:null,preset_name:null,options:{speed:1},chunks_total:0,chunks_done:0,chars_total:4,chars_done:0,attempts:1,priority:0,position:null,eta_seconds:null,result_rendition_id:null,duration_ms:null,error_code:'FACTORY_QUALITY',error_message:'失败',next_attempt_at_ms:null,started_at_ms:1,finished_at_ms:100,created_at_ms:1,updated_at_ms:100,section_position:0,chapter_position:0,attempt_no:1,phase:'reusable',percent:90,needs_disposal:false,holds_slot:false,unconfirmed:false,reuse_until_ms:Date.now()+3600000,failure_preview:null,quality_verdict:null,quality_summary:null,warning_count:null};
  const failedOversize={...failedReusable,id:'j2',section_id:'s2',section_title:'第二节',phase:'ready',needs_disposal:true,reuse_until_ms:null,error_code:'FACTORY_OVERSIZE'};
  const endedBatch={id:'b1',label:'《测试书》全书 · 2 节',created_at_ms:1,job_ids:['j1','j2'],total:2,completed:0,failed:2,canceled:0,active_count:0,remaining_chars:0,status:'ended',finished_at_ms:100,eta_seconds:null,chars_per_second:null};
  const batchActions=[];
  let groupTree;
  await act(async()=>{groupTree=create(wrap(h(BatchGroup,{batch:endedBatch,jobs:[failedReusable,failedOversize],busy:false,act:async a=>{batchActions.push(a);},jobAct:noop})),renderOpts);});
  const retryBtn=buttonByText(groupTree.root,'重试失败');
  assert.ok(retryBtn);
  assert.equal(retryBtn.props.disabled,false);
  assert.equal(buttonByText(groupTree.root,'取消本批'),undefined);
  await act(async()=>retryBtn.props.onClick());
  assert.deepEqual(batchActions,['retry']);
  await act(async()=>groupTree.unmount());

  let oversizeTree;
  await act(async()=>{oversizeTree=create(wrap(h(BatchGroup,{batch:{...endedBatch,job_ids:['j2'],total:1,failed:1},jobs:[failedOversize],busy:false,act:async()=>{},jobAct:noop})),renderOpts);});
  const disabledRetry=buttonByText(oversizeTree.root,'重试失败');
  assert.ok(disabledRetry);
  assert.equal(disabledRetry.props.disabled,true);
  assert.match(disabledRetry.props.title,/需先清理或逐节处理/);
  await act(async()=>oversizeTree.unmount());

  const historyRetries=[];
  let historyTree;
  await act(async()=>{historyTree=create(wrap(h(QueueHistory,{items:[failedReusable,failedOversize],reorder:{active:null,announcement:'',preview:null,pick:noop,move:noop,drop:noop,cancel:noop},busy:false,act:noop,batchRetry:async id=>{historyRetries.push(id);}})),renderOpts);});
  const histBtn=buttonByText(historyTree.root,'重试本批失败');
  assert.ok(histBtn);
  assert.match(textOf(historyTree.toJSON()),/整批重试.*筛选范围外和未加载的任务.*完全重试并再次计费/);
  assert.doesNotMatch(textOf(histBtn),/\d+ 节/);
  assert.equal(histBtn.props.disabled,false);
  await act(async()=>histBtn.props.onClick());
  assert.deepEqual(historyRetries,['b1']);
  await act(async()=>historyTree.unmount());
 }finally{
  globalThis.document.documentElement=prevDocEl;
  if(prevQS===undefined)delete globalThis.document.querySelector;else globalThis.document.querySelector=prevQS;
  if(prevWin===undefined)delete globalThis.window;else globalThis.window=prevWin;
 }
});

test('Add provider sheet configures Factory address, CA policy and secret without chunk fields',async t=>{
 const calls=[];
 const previousWindow=globalThis.window;
 let assigned='';
 globalThis.window={location:{assign:url=>{assigned=url;}}};
 t.after(()=>{if(previousWindow===undefined)delete globalThis.window;else globalThis.window=previousWindow;});
 const kinds=[
  {kind:'minimax',display_name:'MiniMax',default_base_url:'https://api.minimax.io',needs_secret:true,allow_http:false,default_max_concurrency:4,default_chunk_chars:3000,max_chunk_chars:9000,default_timeout_s:300,settings_schema:{fields:[]}},
  {kind:'factory',display_name:'Speech Factory',default_base_url:'',needs_secret:true,allow_http:false,default_max_concurrency:1,default_chunk_chars:100,max_chunk_chars:100,default_timeout_s:300,settings_schema:{fields:[{key:'use_custom_ca',label:'使用专属根证书',type:'boolean',default:false}]}},
 ];
 const created={id:'fac-new',kind:'factory',kind_display_name:'Speech Factory',label:'我的 Factory',base_url:'https://factory.example.com',has_secret:true,settings:{use_custom_ca:true},max_concurrency:1,chunk_chars:100,request_timeout_s:300,enabled:true,health_status:'ok',health_message:'连接和鉴权正常，未检查模型安装情况',health_checked_at_ms:1,catalog_refreshed_at_ms:1,catalog_error:null,model_count:3,enabled_model_count:0,version:1};
 const api={async request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body});
  if(path==='/admin/tts/kinds')return kinds;
  if(path==='/admin/tts/providers'&&options.method==='POST'){
   const body=JSON.parse(options.body);
   if(body.secret==='reject-secret')throw new ApiError('http','请求参数无效',422,'VALIDATION_FAILED');
   return created;
  }
  throw Error('unexpected '+path);
 }};
 let tree;
 await act(async()=>{tree=create(h(AddProviderSheet,{api,onClose:noop}));});
 await settle();
 const factoryRadio=tree.root.findAll(n=>n.props?.role==='radio').find(n=>/Speech Factory/.test(textOf(n)));
 assert.ok(factoryRadio);
 await act(async()=>factoryRadio.props.onClick());await settle();
 await act(async()=>tree.root.find(n=>n.props?.id==='provider-add-label').props.onChange({target:{value:'我的 Factory'}}));
 await act(async()=>tree.root.find(n=>n.props?.id==='provider-add-url').props.onChange({target:{value:'https://factory.example.com/v1'}}));
 const check=tree.root.findAll(n=>n.type==='input'&&n.props.type==='checkbox')[0];
 await act(async()=>check.props.onChange({target:{checked:true}}));
 await act(async()=>tree.root.find(n=>n.props?.id==='provider-add-key').props.onChange({target:{value:'synthetic-factory-key'}}));
 const form=tree.root.findByType('form');
 await act(async()=>form.props.onSubmit({preventDefault:noop}));await settle();
 const post=calls.find(c=>c.method==='POST');
 assert.deepEqual(JSON.parse(post.body),{kind:'factory',label:'我的 Factory',base_url:'https://factory.example.com/v1',secret:'synthetic-factory-key',settings:{use_custom_ca:true}});
 assert.equal(assigned,'/admin/providers/fac-new');
 await act(async()=>tree.unmount());
 // Failed save never reflects the submitted secret in visible errors or navigation.
 let failedTree;
 await act(async()=>{failedTree=create(h(AddProviderSheet,{api,onClose:noop}));});
 await settle();
 const radio2=failedTree.root.findAll(n=>n.props?.role==='radio').find(n=>/Speech Factory/.test(textOf(n)));
 await act(async()=>radio2.props.onClick());await settle();
 await act(async()=>failedTree.root.find(n=>n.props?.id==='provider-add-url').props.onChange({target:{value:'https://factory.example.com'}}));
 await act(async()=>failedTree.root.find(n=>n.props?.id==='provider-add-key').props.onChange({target:{value:'reject-secret'}}));
 await act(async()=>failedTree.root.findByType('form').props.onSubmit({preventDefault:noop}));await settle();
 assert.equal(textOf(failedTree.toJSON()).includes('reject-secret'),false);
 await act(async()=>failedTree.unmount());
});

function factoryProviderFixture(providerExtra={},modelOverrides={}){
 let provider={id:'fac',kind:'factory',kind_display_name:'Speech Factory',label:'Speech Factory',base_url:'https://factory.example.com',has_secret:true,settings:{use_custom_ca:false},max_concurrency:1,chunk_chars:100,request_timeout_s:300,enabled:true,health_status:'ok',health_message:'连接和鉴权正常，未检查模型安装情况',health_checked_at_ms:1,catalog_refreshed_at_ms:1,catalog_error:null,model_count:3,enabled_model_count:0,version:1,...providerExtra};
 const model=(id,key,name)=>({id,provider_id:'fac',model_key:key,display_name:name,enabled:false,present:true,sort_order:['qwen3-tts','cosyvoice3','breeze-tts-2'].indexOf(key),default_voice_key:null,capabilities:{max_input_chars:16777216,count_rule:'chars',timestamps:'sentence',languages:['zh']},option_schema:optionSchema,default_options:{speed:1},model_demo:null,clone_enabled:false,clone_supported:true,...(modelOverrides[id]??{})});
 let models=[model('m-qwen','qwen3-tts','Qwen3-TTS'),model('m-cosy','cosyvoice3','CosyVoice3'),model('m-breeze','breeze-tts-2','Breeze TTS 2')];
 const calls=[];
 const kind={kind:'factory',display_name:'Speech Factory',default_base_url:'',needs_secret:true,allow_http:false,default_max_concurrency:1,default_chunk_chars:100,max_chunk_chars:100,default_timeout_s:300,settings_schema:{fields:[{key:'use_custom_ca',label:'使用专属根证书',type:'boolean',default:false}]}};
 const api={async request(path,options={}){
  calls.push({path,method:options.method??'GET',body:options.body,headers:options.headers,pathParams:options.pathParams});
  if(path==='/admin/tts/kinds')return [kind];
  if(path==='/admin/tts/providers/{id}'){
   if(options.method==='PATCH'){
    const body=JSON.parse(options.body);
    assert.equal(options.headers['If-Match'],`"${provider.version}"`);
    provider={...provider,...body,settings:body.settings??provider.settings,has_secret:true,version:provider.version+1};
    return provider;
   }
   return provider;
  }
  if(path==='/admin/tts/providers/{id}/models')return {items:models};
  if(path==='/admin/tts/providers/{id}/voices')return {items:[],next_cursor:null};
  if(path==='/admin/tts/models/{id}'){
   const body=JSON.parse(options.body);
   models=models.map(m=>m.id===options.pathParams.id?{...m,...body}:m);
   provider={...provider,version:provider.version+1,enabled_model_count:provider.enabled?models.filter(m=>m.present&&m.clone_enabled===true).length:0};
   return models.find(m=>m.id===options.pathParams.id);
  }
  throw Error('unexpected '+path);
 }};
 return {get provider(){return provider;},get models(){return models;},calls,api};
}

test('Provider detail prevents no-op edits and confirms destructive Factory connection and permission changes',async t=>{
 const previousLocation=globalThis.location;
 globalThis.location={pathname:'/admin/providers/fac',search:'',href:'http://localhost/admin/providers/fac'};
 t.after(()=>{if(previousLocation===undefined)delete globalThis.location;else globalThis.location=previousLocation;});
 const f=factoryProviderFixture();
 let tree;
 await act(async()=>{tree=create(h(ProviderDetail,{api:f.api,params:{id:'fac'},headerActions:null}));});
 await settle();
 let text=textOf(tree.toJSON());
 assert.match(text,/https:\/\/factory\.example\.com/);
 assert.match(text,/使用系统信任证书/);
 assert.match(text,/模型与个人声音权限/);
 assert.match(text,/Breeze TTS 2/);
 assert.match(text,/单独安装并试读 Breeze/);
 assert.doesNotMatch(text,/两款/);
 assert.match(text,/允许用户用私有参考声音调用这款模型/);
 assert.doesNotMatch(text,/每块|检查尖音和音色变化|跟随公开预设/);
 assert.doesNotMatch(text,/synthetic-secret/);
 assert.doesNotMatch(text,/启用模型/);
 assert.equal(tree.root.findAll(n=>n.type==='section'&&n.props.className==='factory-model-card').every(card=>card.findAll(n=>n.type==='input'&&n.props.type==='checkbox').length===1),true);
 // An unchanged connection form is blocked before any API call.
 await act(async()=>buttonByText(tree.root,'编辑连接').props.onClick());await settle();
 assert.equal(tree.root.find(n=>n.props?.id==='connection-key').props.value,'');
 assert.equal(tree.root.find(n=>n.props?.id==='connection-key').props.type,'password');
 assert.equal(tree.root.findAll(n=>['connection-concurrency','connection-chunk','connection-timeout'].includes(n.props?.id)).length,0);
 assert.equal(buttonByText(tree.root,'保存').props.disabled,true);
 await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault:noop}));await settle();
 assert.equal(f.calls.some(c=>c.method==='PATCH'&&c.path==='/admin/tts/providers/{id}'),false);
 // Renaming without a new secret would invalidate live work, so it requires explicit confirmation.
 await act(async()=>tree.root.find(n=>n.props?.id==='connection-name').props.onChange({target:{value:'改后的 Factory'}}));
 assert.equal(buttonByText(tree.root,'保存').props.disabled,false);
 await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault:noop}));await settle();
 const renameDialog=()=>openSheet(tree.root,'修改来源名称');
 assert.ok(renameDialog());
 assert.match(textOf(renameDialog()),/未完成、可重试以及已生成待入库的任务会被取消/);
 assert.equal(f.calls.some(c=>c.method==='PATCH'&&c.path==='/admin/tts/providers/{id}'),false);
 await act(async()=>buttonByText(renameDialog(),'取消').props.onClick());await settle();
 assert.equal(renameDialog(),undefined);
 assert.equal(f.calls.some(c=>c.method==='PATCH'&&c.path==='/admin/tts/providers/{id}'),false);
 await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault:noop}));await settle();
 const renameConfirm=()=>openSheet(tree.root,'修改来源名称');
 assert.ok(renameConfirm());
 await act(async()=>buttonByText(renameConfirm(),'保存并继续').props.onClick());await settle();
 let patch=f.calls.find(c=>c.method==='PATCH'&&c.path==='/admin/tts/providers/{id}');
 assert.ok(patch);
 assert.deepEqual(JSON.parse(patch.body),{label:'改后的 Factory'});
 assert.equal(f.provider.label,'改后的 Factory');
 // Editing an address without rotating the secret is rejected client-side.
 await act(async()=>buttonByText(tree.root,'编辑连接').props.onClick());await settle();
 await act(async()=>tree.root.find(n=>n.props?.id==='connection-url').props.onChange({target:{value:'https://next.example.com'}}));
 await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault:noop}));await settle();
 assert.match(textOf(tree.toJSON()),/需要重新填写认证密钥/);
 assert.equal(f.calls.some(c=>c.method==='PATCH'&&c.path==='/admin/tts/providers/{id}'&&JSON.parse(c.body).base_url==='https://next.example.com'),false);
 // Same-target secret rotation sends only the new secret.
 await act(async()=>tree.root.find(n=>n.props?.id==='connection-url').props.onChange({target:{value:'https://factory.example.com'}}));
 await act(async()=>tree.root.find(n=>n.props?.id==='connection-key').props.onChange({target:{value:'rotated-secret'}}));
 await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault:noop}));await settle();
 patch=f.calls.filter(c=>c.method==='PATCH'&&c.path==='/admin/tts/providers/{id}').at(-1);
 assert.deepEqual(JSON.parse(patch.body),{secret:'rotated-secret'});
 assert.equal(textOf(tree.toJSON()).includes('rotated-secret'),false);
 // Target changes send only the target, CA setting and new secret.
 await act(async()=>buttonByText(tree.root,'编辑连接').props.onClick());await settle();
 await act(async()=>tree.root.find(n=>n.props?.id==='connection-url').props.onChange({target:{value:'https://next.example.com'}}));
 await act(async()=>tree.root.find(n=>n.props?.id==='connection-key').props.onChange({target:{value:'next-secret'}}));
 await act(async()=>tree.root.findByType('form').props.onSubmit({preventDefault:noop}));await settle();
 patch=f.calls.filter(c=>c.method==='PATCH'&&c.path==='/admin/tts/providers/{id}').at(-1);
 assert.deepEqual(JSON.parse(patch.body),{base_url:'https://next.example.com',settings:{use_custom_ca:false},secret:'next-secret'});
 assert.match(textOf(tree.toJSON()),/https:\/\/next\.example\.com/);
 assert.equal(textOf(tree.toJSON()).includes('next-secret'),false);
 await act(async()=>tree.unmount());
});

test('Provider detail confirms Factory model changes and uses clone permission as the real switch',async t=>{
 const previousLocation=globalThis.location;
 globalThis.location={pathname:'/admin/providers/fac',search:'',href:'http://localhost/admin/providers/fac'};
 t.after(()=>{if(previousLocation===undefined)delete globalThis.location;else globalThis.location=previousLocation;});
 const f=factoryProviderFixture({}, {
  'm-qwen':{enabled:false,clone_enabled:false},
  'm-cosy':{enabled:false,clone_enabled:true},
 });
 f.provider.enabled_model_count=1;
 f.provider.version=1;
 let tree;
 await act(async()=>{tree=create(h(ProviderDetail,{api:f.api,params:{id:'fac'},headerActions:null}));});
 await settle();
 let text=textOf(tree.toJSON());
 assert.match(text,/未开放个人参考声音（用户不可选）/);
 assert.match(text,/已开放个人参考声音（用户可选）/);
 assert.doesNotMatch(text,/未启用/);
 const cards=()=>tree.root.findAll(n=>n.type==='section'&&n.props.className==='factory-model-card');
 const card=(name)=>cards().find(c=>textOf(c).includes(name));
 assert.equal(cards().every(c=>c.findAll(n=>n.type==='input'&&n.props.type==='checkbox').length===1),true);
 const saveButton=(name)=>buttonByText(card(name),'保存模型设置');
 // Unchanged save does nothing: no confirm and no PATCH.
 assert.equal(saveButton('Qwen3-TTS').props.disabled,true);
 await act(async()=>saveButton('Qwen3-TTS').props.onClick());await settle();
 assert.equal(f.calls.some(c=>c.method==='PATCH'&&c.path==='/admin/tts/models/{id}'),false);
 // Enabling clone access requires confirmation and sends only the changed field.
 const qwenCheck=()=>card('Qwen3-TTS').findAll(n=>n.type==='input'&&n.props.type==='checkbox')[0];
 await act(async()=>qwenCheck().props.onChange({target:{checked:true}}));
 assert.match(textOf(tree.toJSON()),/修改尚未保存/);
 await act(async()=>saveButton('Qwen3-TTS').props.onClick());await settle();
 const qwenDialog=()=>openSheet(tree.root,'保存 Qwen3-TTS 的设置');
 assert.ok(qwenDialog());
 assert.match(textOf(qwenDialog()),/未完成、可重试以及已生成待入库的任务会被取消/);
 assert.equal(f.calls.some(c=>c.method==='PATCH'&&c.path==='/admin/tts/models/{id}'),false);
 await act(async()=>buttonByText(qwenDialog(),'取消').props.onClick());await settle();
 assert.equal(qwenDialog(),undefined);
 assert.equal(f.calls.some(c=>c.method==='PATCH'&&c.path==='/admin/tts/models/{id}'),false);
 await act(async()=>saveButton('Qwen3-TTS').props.onClick());await settle();
 assert.ok(qwenDialog());
 await act(async()=>buttonByText(qwenDialog(),'保存并继续').props.onClick());await settle();
 let modelPatch=f.calls.find(c=>c.method==='PATCH'&&c.path==='/admin/tts/models/{id}');
 assert.ok(modelPatch);
 assert.deepEqual(modelPatch.pathParams,{id:'m-qwen'});
 assert.deepEqual(JSON.parse(modelPatch.body),{clone_enabled:true});
 assert.match(textOf(tree.toJSON()),/已保存 Qwen3-TTS 的设置/);
 // Changing only default options sends only default_options.
 const maxInput=()=>card('CosyVoice3').findAll(n=>n.type==='input'&&n.props?.['data-field']==='max_failed_char_percent')[0];
 await act(async()=>maxInput().props.onChange({target:{value:'0'}}));
 await act(async()=>saveButton('CosyVoice3').props.onClick());await settle();
 const cosyDialog=()=>openSheet(tree.root,'保存 CosyVoice3 的设置');
 assert.ok(cosyDialog());
 await act(async()=>buttonByText(cosyDialog(),'保存并继续').props.onClick());await settle();
 modelPatch=f.calls.filter(c=>c.method==='PATCH'&&c.path==='/admin/tts/models/{id}').at(-1);
 assert.deepEqual(modelPatch.pathParams,{id:'m-cosy'});
 assert.deepEqual(JSON.parse(modelPatch.body),{default_options:{speed:1,max_failed_char_percent:0}});
 assert.equal(JSON.parse(modelPatch.body).clone_enabled,undefined);
 const breezeCheck=card('Breeze TTS 2').find(n=>n.type==='input'&&n.props.type==='checkbox');
 assert.equal(breezeCheck.props.checked,false);
 await act(async()=>breezeCheck.props.onChange({target:{checked:true}}));
 await act(async()=>saveButton('Breeze TTS 2').props.onClick());await settle();
 const breezeDialog=openSheet(tree.root,'保存 Breeze TTS 2 的设置');
 assert.match(textOf(breezeDialog),/所有用户和模型/);
 await act(async()=>buttonByText(breezeDialog,'保存并继续').props.onClick());await settle();
 modelPatch=f.calls.filter(c=>c.method==='PATCH'&&c.path==='/admin/tts/models/{id}').at(-1);
 assert.deepEqual(modelPatch.pathParams,{id:'m-breeze'});
 assert.deepEqual(JSON.parse(modelPatch.body),{clone_enabled:true});
 await act(async()=>tree.unmount());
});

test('Factory model status reflects a disabled source even when clone permission is open',async t=>{
 const previousLocation=globalThis.location;
 globalThis.location={pathname:'/admin/providers/fac',search:'',href:'http://localhost/admin/providers/fac'};
 t.after(()=>{if(previousLocation===undefined)delete globalThis.location;else globalThis.location=previousLocation;});
 const f=factoryProviderFixture({enabled:false,enabled_model_count:0}, {'m-cosy':{clone_enabled:true}});
 let tree;
 await act(async()=>{tree=create(h(ProviderDetail,{api:f.api,params:{id:'fac'},headerActions:null}));});
 await settle();
 assert.match(textOf(tree.toJSON()),/已开放权限，但来源已停用后用户不可选/);
 await act(async()=>tree.unmount());
});

test('Factory quality sheet marks old-revision warnings and keeps the frozen revision wording',async t=>{
 const meta={rendition_id:'a1',revision_id:'r1',verdict:'passed_with_warnings',summary:{total_chars:4,failed_chars:3,failed_segments:1,failed_char_percent:75,max_failed_char_percent:80},warning_count:1,duration_ms:2000,samples:48000,report_parts:['timeline','quality'],offset_unit:'unicode_codepoint',utf16_unit:'utf16_code_unit',time_unit:'millisecond'};
 const detail={id:'s1',book_id:'b1',chapter_id:'c1',title:'节',position:0,version:1,book_title:'书',chapter_title:'章',current_revision:{id:'r2',number:2,char_count:4,origin:'edit',created_at_ms:2},prev:null,next:null};
 const item={ordinal:0,chunk:0,attempt:1,aligned:true,marks:0,start_char:0,end_char:2,start_utf16:0,end_utf16:2,start_ms:100,end_ms:400,chars:2,reasons:['length'],repair_round:0,restored:null};
 const api={async request(path){
  if(path==='/audio/{id}/quality')return meta;
  if(path==='/sections/{id}')return detail;
  if(path==='/sections/{id}/text')return {revision_id:'r1',number:1,char_count:4,text:'甲乙丙丁'};
  if(path==='/audio/{id}/quality/warnings')return {rendition_id:'a1',revision_id:'r1',items:[item],total:1,next_after:null,offset_unit:'unicode_codepoint',utf16_unit:'utf16_code_unit',time_unit:'millisecond'};
  throw Error('unexpected '+path);
 }};
 let tree;
 await act(async()=>{tree=create(h(QualityHost,{api,refresh:noop},h(FactoryQualityLink,{target:{renditionId:'a1',sectionId:'s1',title:'旧版声音',verdict:'passed_with_warnings',warningCount:1}})));});
 t.after(async()=>{await act(async()=>tree.unmount());});
 const link=buttons(tree.root).find(b=>/查看质检与警告/.test(b.props['aria-label']??''));
 await act(async()=>link.props.onClick());await settle();
 await act(async()=>buttonByText(tree.root,'加载警告列表').props.onClick());await settle();
 const text=textOf(tree.toJSON());
 assert.match(text,/旧正文/);
 assert.match(text,/打开原版并试听/);
 assert.match(text,/原文第 1–2 字/);
});

test('warning locate request commits the same-page rendition position and freezes section identity',async t=>{
 const previousLocation=globalThis.location;
 globalThis.location={pathname:'/books/b/chapters/c/sections/s',search:'',href:'http://localhost/books/b/chapters/c/sections/s'};
 t.after(()=>{if(previousLocation===undefined)delete globalThis.location;else globalThis.location=previousLocation;});
 const {locateFactoryWarning}=await import('../src/features/reading/warning-locate.ts');
 const calls=[];
 let state={phase:'idle',error:'',queue:[],index:-1,rendition:null};
 const listeners=new Set();
 const fakePlayer={snapshot:()=>state,subscribe:fn=>{listeners.add(fn);return()=>listeners.delete(fn);},async start(bookId,sectionId,renditionId){calls.push(['start',bookId,sectionId,renditionId]);state={phase:'ready',error:'',queue:[{id:sectionId}],index:0,rendition:{id:renditionId}};for(const fn of listeners)fn();},seek(seconds){calls.push(['seek',seconds]);},async play(){calls.push(['play']);state={...state,phase:'playing'};}};
 const href=locateFactoryWarning({bookId:'b',chapterId:'c',sectionId:'s',renditionId:'a1',revisionId:'r1',isCurrentRevision:true,startChar:1,endChar:3,startMs:6520,endMs:9260},fakePlayer);
 assert.equal(href,'/books/b/chapters/c/sections/s');
 const pending=currentWarningLocate();
 assert.ok(pending);
 assert.equal(pending.sectionId,'s');
 assert.equal(pending.revisionId,'r1');
 assert.equal(pending.renditionId,'a1');
 assert.equal(pending.startChar,1);
 assert.equal(pending.endChar,3);
 assert.equal(pending.startMs,6520);
 await new Promise(r=>setTimeout(r,20));
 assert.deepEqual(calls,[['start','b','s','a1'],['seek',6.52],['play']]);
 clearWarningLocate(pending.id);
 assert.equal(currentWarningLocate(),null);
});

test('Factory quality locate closes the quality sheet and caller overlay before locating the warning',async t=>{
 const previousLocation=globalThis.location;
 globalThis.location={pathname:'/books/b1/chapters/c1/sections/s1',search:'',href:'http://localhost/books/b1/chapters/c1/sections/s1'};
 t.after(()=>{if(previousLocation===undefined)delete globalThis.location;else globalThis.location=previousLocation;});
 clearWarningLocate();clearWarningLocateFailure();
 const meta={rendition_id:'a1',revision_id:'r1',verdict:'passed_with_warnings',summary:{total_chars:4,failed_chars:3,failed_segments:1,failed_char_percent:75,max_failed_char_percent:80},warning_count:1,duration_ms:2000,samples:48000,report_parts:['timeline','quality'],offset_unit:'unicode_codepoint',utf16_unit:'utf16_code_unit',time_unit:'millisecond'};
 const detail={id:'s1',book_id:'b1',chapter_id:'c1',title:'节',position:0,version:1,book_title:'书',chapter_title:'章',current_revision:{id:'r1',number:1,char_count:4,origin:'paste',created_at_ms:1},prev:null,next:null};
 const item={ordinal:0,chunk:0,attempt:1,aligned:true,marks:0,start_char:1,end_char:2,start_utf16:1,end_utf16:2,start_ms:1000,end_ms:1500,chars:1,reasons:['pace'],repair_round:0,restored:null};
 const api={async request(path){
  if(path==='/audio/{id}/quality')return meta;
  if(path==='/sections/{id}')return detail;
  if(path==='/sections/{id}/text')return {revision_id:'r1',number:1,char_count:4,text:'甲乙丙丁'};
  if(path==='/audio/{id}/quality/warnings')return {rendition_id:'a1',revision_id:'r1',items:[item],total:1,next_after:null,offset_unit:'unicode_codepoint',utf16_unit:'utf16_code_unit',time_unit:'millisecond'};
  throw Error('unexpected '+path);
 }};
 let located=0,tree;
 await act(async()=>{tree=create(h(QualityHost,{api,refresh:noop,onLocateWarning:()=>{located++;}},h(FactoryQualityLink,{target:{renditionId:'a1',sectionId:'s1',title:'我的声音 · 第 1 版',verdict:'passed_with_warnings',warningCount:1}})));});
 t.after(async()=>{await act(async()=>tree.unmount());clearWarningLocate();clearWarningLocateFailure();});
 const link=buttons(tree.root).find(b=>/查看质检与警告/.test(b.props['aria-label']??''));
 await act(async()=>link.props.onClick());await settle();
 await act(async()=>buttonByText(tree.root,'加载警告列表').props.onClick());await settle();
 await act(async()=>buttonByText(tree.root,'定位原文并试听').props.onClick());await settle();
 assert.equal(located,1);
 const pending=currentWarningLocate();
 assert.ok(pending);
 assert.equal(pending.sectionId,'s1');
 assert.equal(pending.revisionId,'r1');
 assert.equal(pending.renditionId,'a1');
 assert.equal(pending.startChar,1);
 assert.equal(pending.endChar,2);
 assert.equal(pending.startMs,1000);
 assert.doesNotMatch(textOf(tree.toJSON()),/质检摘要|加载警告列表/);
});

test('warning playback supersedes same-section version loads and cancels stale requests promptly',async()=>{
 clearWarningLocate();clearWarningLocateFailure();
 const calls=[],listeners=new Set();
 let state={phase:'loading',error:'',queue:[{id:'s'}],index:0,rendition:null};
 const notify=()=>{for(const fn of listeners)fn();};
 const fakePlayer={
  snapshot:()=>state,
  subscribe:fn=>{listeners.add(fn);return()=>listeners.delete(fn);},
  async start(_bookId,sectionId,renditionId){
   calls.push(['start',sectionId,renditionId]);
   if(renditionId==='a2'){
    state={phase:'ready',error:'',queue:[{id:sectionId}],index:0,rendition:{id:renditionId}};
    notify();
   } else {
    state={phase:'loading',error:'',queue:[{id:sectionId}],index:0,rendition:null};
    notify();
   }
  },
  seek(seconds){calls.push(['seek',seconds]);},
  async play(){calls.push(['play']);state={...state,phase:'playing'};notify();},
 };
 // The same section is already loading another rendition: the new target still wins.
 await Promise.race([
  playRenditionAt(fakePlayer,'b','s','a2',2000),
  new Promise((_,reject)=>setTimeout(()=>reject(new Error('same-section switch timed out')),500)),
 ]);
 assert.deepEqual(calls.slice(0,3),[['start','s','a2'],['seek',2],['play']]);
 // A newer warning request cancels the older version before it can seek or play.
 const previousLocation=globalThis.location;
 globalThis.location={pathname:'/books/b/chapters/c/sections/s',search:'',href:'http://localhost/books/b/chapters/c/sections/s'};
 try{
  const {locateFactoryWarning}=await import('../src/features/reading/warning-locate.ts');
  calls.length=0;
  const target=renditionId=>({bookId:'b',chapterId:'c',sectionId:'s',renditionId,revisionId:'r1',isCurrentRevision:true,startChar:1,endChar:2,startMs:2500,endMs:3000});
  locateFactoryWarning(target('a1'),fakePlayer);
  await new Promise(r=>setTimeout(r,0));
  const first=currentWarningLocate();
  assert.ok(first);
  locateFactoryWarning(target('a2'),fakePlayer);
  await new Promise(r=>setTimeout(r,20));
  const second=currentWarningLocate();
  assert.ok(second);
  assert.notEqual(second.id,first.id);
  assert.equal(second.renditionId,'a2');
  assert.equal(calls.filter(c=>c[0]==='seek').length,1);
  assert.deepEqual(calls.find(c=>c[0]==='seek'),['seek',2.5]);
  // Canceling the request that is still waiting for a1 aborts its playback wait.
  locateFactoryWarning(target('a1'),fakePlayer);
  await new Promise(r=>setTimeout(r,0));
  const pending=currentWarningLocate();
  assert.equal(pending.renditionId,'a1');
  const beforeSeek=calls.filter(c=>c[0]==='seek').length;
  cancelWarningLocate(pending.id);
  await new Promise(r=>setTimeout(r,20));
  assert.equal(currentWarningLocate(),null);
  assert.equal(calls.filter(c=>c[0]==='seek').length,beforeSeek);
  assert.equal(currentWarningLocateFailure(),null);
 } finally {
  if(previousLocation===undefined)delete globalThis.location;else globalThis.location=previousLocation;
  clearWarningLocate();clearWarningLocateFailure();
 }
});

test('legacy default-save 412 keeps the enqueued job and supports skipping without duplicate submissions',async t=>{
 const preset={id:'p1',provider_id:'pr1',model_id:'m1',model_key:'fake-fast',voice_key:'fake-low',name:'验收预设',note:'',summary:'',voice_display_name:'合成声音',model_display_name:'合成模型',provider_label:'合成来源',provider_kind:'fake',enabled:true,is_site_default:true,book_only:false,available:true,version:1,sort_order:0,options:{},provider_health:'ok',capabilities:{max_input_chars:5000,count_rule:'chars',timestamps:'none',languages:['zh']},demo:null};
 let generatePosts=0,defaultPuts=0;
 const queued=[];
 const api={async request(path,options={}){
  if(path==='/books/{id}/tts-defaults'){
   if(options.method==='PUT'){defaultPuts++;throw new ApiError('http','声音版本已更新。',412,'VERSION_MISMATCH');}
   return {is_explicit:true,preset_id:'p1',reference_voice_id:null,effective_preset_id:'p1',preset:null,model_id:'m1',voice_key:'fake-low',options:{}};
  }
  if(path==='/tts/presets')return {items:[preset]};
  if(path==='/tts/clone-models')return {items:[]};
  if(path==='/reference-voices')return {items:[]};
  if(path==='/speech-workflow')return disabledFlow;
  if(path==='/jobs/quality-policy')return {version:1,recipient:null};
  if(path.endsWith('/generate')&&options.method==='POST'){generatePosts++;return {id:'job-old'};}
  throw Error('unexpected '+path);
 }};
 let tree;
 await act(async()=>{tree=create(h(DemoProvider,{pauseMain:noop},h(GenerateSheet,{api,sectionId:'s1',bookId:'b1',title:'旧来源节',onClose:noop,onQueued:job=>{queued.push(job);}})));});
 t.after(async()=>{await act(async()=>tree.unmount());});
 await settle();
 await act(async()=>buttonByText(tree.root,'加入生成队列').props.onClick());await settle();
 assert.equal(generatePosts,1);
 assert.equal(defaultPuts,1);
 let text=textOf(tree.toJSON());
 assert.match(text,/已加入队列，但本书默认声音没有保存/);
 assert.ok(buttonByText(tree.root,'跳过保存默认并继续'));
 // Refreshing after the 412 must keep the queued job and never re-POST generate.
 await act(async()=>buttonByText(tree.root,'重新读取正文与声音').props.onClick());await settle();
 assert.equal(generatePosts,1);
 assert.ok(buttonByText(tree.root,'继续'));
 const saveLabel=tree.root.findAll(n=>n.type==='label'&&textOf(n).includes('设为本书默认'))[0];
 assert.ok(saveLabel);
 const checkbox=saveLabel.findAll(n=>n.type==='input'&&n.props.type==='checkbox')[0];
 await act(async()=>checkbox.props.onChange({target:{checked:false}}));
 await act(async()=>buttonByText(tree.root,'继续').props.onClick());await settle();
 assert.equal(generatePosts,1);
 assert.equal(defaultPuts,1);
 assert.deepEqual(queued,['job-old']);
 // A second continue cannot submit or notify again.
 await act(async()=>buttonByText(tree.root,'继续')?.props.onClick());await settle();
 assert.equal(generatePosts,1);
 assert.equal(defaultPuts,1);
 assert.deepEqual(queued,['job-old']);
});

test('QueueHistory associates each failed job row with its batch retry button when a book has multiple batches',async()=>{
 const {PreferencesProvider}=await import('../src/features/reading/PreferencesProvider.tsx');
 const {PlayerProvider}=await import('../src/features/player/PlayerProvider.tsx');
 const prevDocEl=globalThis.document.documentElement;
 const prevQS=globalThis.document.querySelector;
 const prevWin=globalThis.window;
 globalThis.document.documentElement={dataset:{}};
 globalThis.document.querySelector=()=>null;
 globalThis.window={addEventListener:noop,removeEventListener:noop,dispatchEvent:noop,matchMedia:()=>({matches:false,addEventListener:noop,removeEventListener:noop})};
 let tree;
 try{
  const fakeApi={request:async()=>null,requestWithMeta:async()=>({body:{theme:'light',font_size:18,line_height:1.8,content_width:'medium',playback_rate:1,sleep_timer_minutes:null},etag:'"1"',status:200,headers:new Headers()})};
  const mockAudio=()=>({addEventListener:noop,removeEventListener:noop,pause:noop,load:noop,play:async()=>{},currentTime:0,playbackRate:1,duration:0,paused:true,readyState:0,src:'',dataset:{},removeAttribute:noop,getAttribute:()=>null});
  const renderOpts={createNodeMock:el=>el.type==='audio'?mockAudio():null};
  const retried=[];
  const makeJob=(id,batch_id,section_title,extra={})=>({
   id,kind:'section',status:'failed',control:null,batch_id,
   book_id:'book-1',book_title:'测试书',book_cover_url:null,
   chapter_id:'ch-1',chapter_title:'第一章',chapter_position:0,
   section_id:`sec-${id}`,section_title,section_position:0,revision_number:1,
   provider_id:'p1',provider_label:'合成来源',model_display_name:'模型',voice_display_name:'声音',
   preset_id:null,preset_name:null,options:{},
   chunks_total:0,chunks_done:0,chars_total:10,chars_done:0,attempts:1,priority:0,
   created_at_ms:100,updated_at_ms:200,started_at_ms:100,finished_at_ms:200,
   duration_ms:null,next_attempt_at_ms:null,position:null,eta_seconds:null,
   result_rendition_id:null,error_code:'TTS_ERROR',error_message:'失败',
   ...extra,
  });
  const items=[
   makeJob('j1','batch-a','第一节'),
   makeJob('j2','batch-b','第二节',{attempt_no:1,phase:'ready',needs_disposal:true}),
   makeJob('j3','batch-a','第三节'),
   makeJob('j4',null,'第四节'),
  ];
  const reorder={active:null,announcement:'',pick:noop,move:noop,drop:noop,cancel:noop,disabled:true};
  await act(async()=>{
   tree=create(h(PreferencesProvider,{api:fakeApi,actor:'u1'},h(PlayerProvider,{api:fakeApi},h(QueueHistory,{
    items,reorder,busy:false,act:noop,
    batchRetry:async id=>{retried.push(id);},
   }))),renderOpts);
  });
  const batchButtons=tree.root.findAll(n=>n.type==='button'&&n.props['data-batch-id']);
  assert.equal(batchButtons.length,2);
  assert.equal(batchButtons[0].props['data-batch-id'],'batch-a');
  assert.equal(batchButtons[0].props.disabled,false);
  assert.equal(textOf(batchButtons[0]),'批次 1 · 整批重试');
  assert.match(textOf(tree.toJSON()),/当前显示 4 节/);
  assert.match(textOf(tree.toJSON()),/筛选范围外和未加载的任务.*完全重试/);
  assert.doesNotMatch(textOf(batchButtons[0]),/2 节/);
  assert.equal(batchButtons[1].props['data-batch-id'],'batch-b');
  assert.equal(batchButtons[1].props.disabled,true);
  assert.equal(textOf(batchButtons[1]),'批次 2 · 整批重试');
  const tags=tree.root.findAll(n=>n.type==='span'&&n.props.className==='queue-batch-tag');
  assert.deepEqual(tags.map(n=>[n.props['data-batch-id'],textOf(n)]),[
   ['batch-a','批次 1'],
   ['batch-b','批次 2'],
   ['batch-a','批次 1'],
  ]);
  await act(async()=>batchButtons[0].props.onClick());
  assert.deepEqual(retried,['batch-a']);

  // A chapter-filtered page may only show protected members. Appending a
  // retryable row enables the batch action without guessing its total size.
  const protectedRows=[
   makeJob('q1','batch-a','质检保护',{quality:{state:'passed',batch_hold:true}}),
   makeJob('q2','batch-a','漏读',{quality:{state:'missing'}}),
   makeJob('q3','batch-a','自动朗读',{automatic:{phase:'merging'}}),
  ];
  const page=(rows,next_cursor)=>h(PreferencesProvider,{api:fakeApi,actor:'u1'},h(PlayerProvider,{api:fakeApi},
   h(QueueHistoryPager,{history:{items:rows,next_cursor,loading:false,stale:false,more:()=>tree.update(page([...rows,items[0]],null))}},
    h(QueueHistory,{items:rows,reorder,busy:false,act:noop,batchRetry:async id=>{retried.push(id);}}))));
  await act(async()=>tree.update(page(protectedRows,'older')));
  const retry=()=>buttonByText(tree.root,'重试本批失败');
  assert.equal(retry().props.disabled,true);
  assert.match(retry().props.title,/当前显示的任务/);
  // The test renderer has no IntersectionObserver, so use the manual fallback.
  await act(async()=>buttonByText(tree.root,'加载更多').props.onClick());
  assert.equal(retry().props.disabled,false);
  const warning=tree.root.findByProps({id:retry().props['aria-describedby']});
  assert.match(textOf(warning),/筛选范围外和未加载的任务.*完全重试/);
  assert.doesNotMatch(textOf(retry()),/\d+ 节/);
  await act(async()=>retry().props.onClick());
  assert.deepEqual(retried,['batch-a','batch-a']);
 }finally{
  if(tree)await act(async()=>tree.unmount());
  globalThis.document.documentElement=prevDocEl;
  if(prevQS===undefined)delete globalThis.document.querySelector;else globalThis.document.querySelector=prevQS;
  if(prevWin===undefined)delete globalThis.window;else globalThis.window=prevWin;
 }
});
