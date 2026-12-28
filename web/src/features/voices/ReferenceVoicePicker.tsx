import type {components} from '../../api/schema';
type Model=components['schemas']['CloneModel'];
import {Tag} from '../../ui/Tag';
import {AudioDownload} from '../../ui/AudioDownload';
import {BREEZE_MODEL_KEY,hasBreezeMarker} from '../tts/factory';
import {durationLabel,languageLabel,type ReferenceVoice} from './data';
import {VoicePreviewButton} from './VoicePreviewButton';
import './ReferenceVoicePicker.css';

export function blockedReason(voice:ReferenceVoice,model:Model){
 if(model.provider_kind==='factory'){
  if(!voice.transcript.trim())return '请先补充逐字稿';
  if(voice.language!=='zh')return 'Factory 需要中文（普通话）参考音';
  if(voice.duration_ms<3000||voice.duration_ms>30000)return 'Factory 需要 3–30 秒录音';
  if(/<\||\|>|[\u0000-\u0008\u000b\u000c\u000e-\u001f]/.test(voice.transcript))return '逐字稿含不支持的字符，请修改';
  if(model.model_key===BREEZE_MODEL_KEY&&hasBreezeMarker(voice.transcript))return '请移除逐字稿中的半角方括号或控制标记';
  if(model.incompatible_reference_ids.includes(voice.id))return '该模型不支持这段录音';
  return '';
 }
 if(model.requires_transcript&&!voice.transcript.trim())return '请先补充逐字稿';
 if(model.incompatible_reference_ids.includes(voice.id))return '该模型不支持这段录音';
 if(referenceIneligible(voice,referenceMinDurationMs(model.provider_kind)))return MINIMAX_REFERENCE_MIN_REASON;
 return '';
}

type Props={model?:Model;items:ReferenceVoice[]|null;value:string;onChange:(id:string)=>void;disabled?:boolean;error?:string;
 /**
  * 当前模型来源要求的最短克隆素材时长。
  * 较短的个人声音会标记为 `aria-disabled` 并说明来源限制。
  */
 minDurationMs?:number;minReason?:string};

/**
 * MiniMax 云端克隆要求 10 秒至 5 分钟的录音，
 * VoiceStudio 接受声音库中的 3 秒至 5 分钟录音。
 * `undefined` 表示来源尚未加载或没有时长限制。
 */
export const MINIMAX_REFERENCE_MIN_MS=10_000;
export const MINIMAX_REFERENCE_MIN_REASON='MiniMax 云端克隆要求 10 秒–5 分钟音频（VoiceStudio 可用）';
export function referenceMinDurationMs(providerKind:string|undefined):number|undefined{
 return providerKind==='minimax'?MINIMAX_REFERENCE_MIN_MS:undefined;
}
export function referenceIneligible(voice:ReferenceVoice,minDurationMs:number|undefined):boolean{
 return minDurationMs!==undefined&&voice.duration_ms<minDurationMs;
}

/**
 * 两个生成面板共用的个人参考声音选择器。与 `PresetPicker` 一致，试听按钮和单选标签并列，
 * 避免按钮文字混入单选项的无障碍名称，同时保留原生键盘操作。
 */
export function ReferenceVoicePicker({model,items,value,onChange,disabled=false,error,minDurationMs,minReason}:Props){
 if(error)return <p className="rv-picker-error" role="alert">{error}</p>;
 if(!items)return <p className="rv-picker-status" role="status">正在读取参考声音…</p>;
 const source=model?.provider_kind==='voicestudio'?items.find(item=>item.id===value):undefined;
 return <section className="rv-picker" aria-label="参考声音">
  <div className="rv-picker-head"><span id="rv-picker-label">参考声音</span><a href="/voices">管理参考声音</a></div>
  {model?.studio_policy?.language!=='metadata'&&source?.language==='yue'&&<p className="rv-picker-status" role="status">参考录音保留粤语，口音取决于录音。生成语言为 中文（普通话）（zh）。</p>}
  {model?.provider_kind==='factory'&&<p className="rv-picker-hint">
   请选择 3–30 秒的普通话录音，附准确逐字稿。建议先试 {model.model_key===BREEZE_MODEL_KEY?'5–8':'3–5'} 秒的完整短句。书架不会自动截取样音。
   {model.model_key===BREEZE_MODEL_KEY&&'Breeze 按自然文本朗读，注音提示用于质检。朗读内容和逐字稿请勿使用半角方括号或控制标记。'}
  </p>}
  <div className="rv-picker-options" role="radiogroup" aria-labelledby="rv-picker-label">
   {items.map(voice=>{
    const reason=model?blockedReason(voice,model):'';
    const ineligible=!!reason||referenceIneligible(voice,minDurationMs);
    return <div className={`rv-option ${value===voice.id?'selected':''} ${ineligible?'rv-option-ineligible':''}`} key={voice.id} onClick={()=>{if(!disabled&&!ineligible)onChange(voice.id);}}>
    <label className="rv-option-radio">
     {/* The native radio carries the disabled semantics; `aria-disabled` sits
         on the control itself, the class is only a CSS hook. */}
     <input type="radio" name="reference-voice" value={voice.id} checked={value===voice.id} disabled={disabled||ineligible} aria-disabled={ineligible||undefined} onChange={()=>onChange(voice.id)}/>
     <span className="rv-option-body"><b>{voice.name}</b><small>{ineligible
      ?<span className="rv-warn">时长 {durationLabel(voice.duration_ms)} · {reason||minReason||'该来源不支持这段参考声音'}</span>
      :<><Tag>{languageLabel(voice.language)}</Tag>{durationLabel(voice.duration_ms)}</>}</small></span>
    </label>
    <VoicePreviewButton voice={voice} compact/>
    <AudioDownload id={voice.id} label={voice.name} src={voice.audio_url} extension="wav"/>
   </div>;})}
   {!items.length&&<p className="rv-picker-empty">{model?.provider_kind==='factory'?'还没有参考声音。上传一段中文、3–30 秒的清晰单人干声并填写逐字稿后，即可在这里选择。':'还没有参考声音。上传一段 3–30 秒的清晰单人干声后，即可在这里选择。'}</p>}
  </div>
 </section>;
}
