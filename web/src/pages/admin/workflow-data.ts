import type {components} from '../../api/schema';
import {validModel,type ReadingModel} from '../../features/tts/reading-ai';

type Schemas=components['schemas'];
export type Workflow=Schemas['WorkflowAdmin'];
export type Settings=Workflow['settings'];
export type TextRoute=Schemas['TextRoute'];
export type Purpose=keyof Workflow['stt'];
export const roles={alignment:'逐词跟读',manual:'手动质检',automatic:'智能工作流'};
export const modes={disabled:'关闭智能优化',standard:'默认普通，可选智能',smart:'默认智能，可改普通',required:'仅允许智能优化'};
export const listening={off:'不听审',fallback:'最后兜底',suspect:'发现疑点时',always:'全程听审'};
export const textServices=['local','openai','deepseek'] as const;
export const textSteps=['segment','annotate','analyze'] as const;
export type TextStep=typeof textSteps[number];
export const labels={segment:'语义分句',annotate:'多音字注音',analyze:'综合分析'};
export function workflowData(value:unknown){
  const r=value as Workflow,w=r?.settings;
  if(!w||!Number.isSafeInteger(r.version)||r.version<1||!Object.hasOwn(modes,w.mode)||!Object.hasOwn(listening,w.listen)
    ||!Number.isSafeInteger(w.limit)||w.limit<1||w.limit>6
    ||w.tone_policy!==undefined&&!['lenient','strict'].includes(w.tone_policy)
    ||[w.transcribe,w.tones,w.acoustic,w.retake].some(v=>typeof v!=='boolean')
    ||textSteps.some(k=>w[k]!==null&&(!textServices.includes(w[k]?.service)||!validModel(w[k]?.model)))
    ||!r.stt||Object.keys(roles).some(k=>{
      const route=r.stt[k as Purpose];
      return !route||!['local','openai'].includes(route.service)||typeof route.model!=='string'
        ||(route.service==='openai'&&!validModel(route.model));
    }))throw Error('invalid workflow');
  return r;
}
export function enabled(services:ReadingModel[],service:ReadingModel['service']){
  return services.find(s=>s.service===service&&s.enabled);
}
export function requirements(w:Settings,services:ReadingModel[]){
  if(w.mode==='disabled')return '';
  if(!(w.acoustic||w.transcribe||w.tones)&&(w.analyze||['fallback','suspect'].includes(w.listen)||(w.retake&&w.listen!=='always')))
    return '请至少打开一项检测，或关闭依赖检测的综合分析、疑点听审和自动重读。';
  for(const k of textSteps){
    const route=w[k];
    if(route&&!validModel(route.model))return '请填写「'+labels[k]+'」的模型 ID。';
  }
  const needed=[...textSteps.map(k=>w[k]?.service),w.tones?'hanziflow':null,w.listen!=='off'?'openai':null] as const;
  for(const service of needed){
    if(!service)continue;
    const item=enabled(services,service);
    if(!item)return '有步骤缺少已启用的连接，请前往「AI 服务商」设置或关闭该步骤。';
    if(w.mode==='required'&&!item.shared)return '强制启用前，请把「'+item.name+'」开放给所有用户。';
  }
  return '';
}
