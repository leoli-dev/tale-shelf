import type {operations} from '../../api/schema';
import {record} from './types.ts';

export type AcousticReport=operations['inspect_acoustics']['responses'][200]['content']['application/json'];
export const labels={
 high_tone:'持续尖音',
 voice_change:'相邻片段音高与音色变化',
 reference_difference:'与参考音的音高和音色差异',
} satisfies Record<AcousticReport['events'][number]['kind'],string>;

function count(value:unknown,max=600000):value is number{
 return typeof value==='number'&&Number.isSafeInteger(value)&&value>=0&&value<=max;
}
export function acousticView(value:unknown):AcousticReport{
 if(record(value)&&count(value.duration_ms)&&count(value.voiced_percent,100)
  &&count(value.comparisons)&&count(value.reference_comparisons)
  &&(value.mode==='chunks'||value.mode==='windows')
  &&(value.reference==='available'||value.reference==='unavailable'||value.reference==='insufficient')
  &&typeof value.truncated==='boolean'&&Array.isArray(value.events)&&value.events.length<=32){
  const duration=value.duration_ms;
  if(value.events.every(e=>record(e)&&typeof e.kind==='string'&&Object.hasOwn(labels,e.kind)
    &&count(e.start_ms)&&count(e.end_ms,duration)&&e.start_ms<e.end_ms))return value as AcousticReport;
 }
 throw Error('无法读取声学分析结果');
}
export function comparisonCopy(r:AcousticReport){
 const mode=r.mode==='chunks'?'按已验证的合成分块':'缺少可比的分块边界，按滑动窗口';
 return mode+(r.comparisons?'比较了 '+r.comparisons+' 组相邻片段。':'分析。可比语音不足，无法判断相邻片段变化。');
}
