import type {components} from '../../api/schema';
export type ReferenceVoice=components['schemas']['ReferenceVoice'];
export type ReferenceVoiceList=components['schemas']['ReferenceVoiceList'];
export type ReferenceVoiceEdit=components['schemas']['ReferenceVoiceEdit'];
export type ReferenceVoiceTranscript=components['schemas']['ReferenceVoiceTranscript'];
function record(value:unknown):value is Record<string,unknown>{return typeof value==='object'&&value!==null&&!Array.isArray(value);}
export const LANGUAGES=[{value:'zh',label:'中文（普通话）'},{value:'yue',label:'粤语'},{value:'en',label:'英语'},{value:'ja',label:'日语'},{value:'ko',label:'韩语'}] as const;
export function languageLabel(value:string):string{
 return LANGUAGES.find(entry=>entry.value===value)?.label??value;
}
/** 按 `m:ss.d` 显示时长，秒数固定两位，例如 `0:06.4`。 */
export function durationLabel(ms:number):string{
 const tenths=Math.round(ms/100),minutes=Math.floor(tenths/600),seconds=tenths%600;
 return `${minutes}:${String(Math.floor(seconds/10)).padStart(2,'0')}.${seconds%10}`;
}
export function sizeLabel(bytes:number):string{
 return bytes>=1024*1024?`${(bytes/(1024*1024)).toFixed(1)} MB`:`${Math.max(1,Math.round(bytes/1024))} KB`;
}
const VOICE_LANGUAGES=new Set(LANGUAGES.map(entry=>entry.value as string));
function safeInteger(value:unknown):value is number{
 return typeof value==='number'&&Number.isSafeInteger(value);
}
export function isReferenceVoice(value:unknown):value is ReferenceVoice{
 return record(value)
  &&typeof value.id==='string'&&/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value.id)
  &&typeof value.name==='string'&&Array.from(value.name).length>0&&Array.from(value.name).length<=40
  &&typeof value.language==='string'&&VOICE_LANGUAGES.has(value.language)
  &&safeInteger(value.duration_ms)&&value.duration_ms>=3000&&value.duration_ms<=300000
  &&safeInteger(value.byte_size)&&value.byte_size>0
  &&typeof value.transcript==='string'&&Array.from(value.transcript).length<=2000
  &&typeof value.has_transcript==='boolean'&&typeof value.minimax_eligible==='boolean'
  &&safeInteger(value.default_book_count)&&value.default_book_count>=0
  &&safeInteger(value.version)&&value.version>=1
  &&value.audio_url===`/api/v1/reference-voices/${value.id}/audio`;
}
/** 运行时接口可能返回生成的联合类型尚未收录的新值。 */
export function referenceVoiceView(value:unknown):ReferenceVoice{
 if(!isReferenceVoice(value))throw Error('参考声音没有加载出来，请重试。');
 return value;
}
export function referenceVoicesView(value:unknown):ReferenceVoiceList{
 if(!record(value)||!Array.isArray(value.items)||!value.items.every(isReferenceVoice))throw Error('参考声音没有加载出来，请重试。');
 return value as unknown as ReferenceVoiceList;
}
export function transcriptView(value:unknown):ReferenceVoiceTranscript{
 if(!record(value)||typeof value.transcript!=='string'||!safeInteger(value.latency_ms)||value.latency_ms<0)throw Error('转写结果没有返回，请重试。');
 return value as unknown as ReferenceVoiceTranscript;
}
/** 严格检查转写按钮可用标记的数据结构。 */
export function sttAvailabilityView(value:unknown):boolean{
 if(!record(value)||typeof value.available!=='boolean')throw Error('语音识别状态没有加载出来，请重试。');
 return value.available;
}
/**
 * 从书籍默认配置选择参考声音。`undefined` 表示声音库仍在加载，`''` 表示不使用参考声音。
 * 默认声音仍在库中时返回其标识，已删除则回退到不使用参考声音。
 */
export function defaultReferenceSelection(reference:string|null|undefined,items:ReferenceVoice[]|null):string|undefined{
 if(items===null)return undefined;
 return reference&&items.some(voice=>voice.id===reference)?reference:'';
}