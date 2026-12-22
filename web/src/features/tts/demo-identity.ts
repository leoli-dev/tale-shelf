import type {Options} from './types';
import type {DemoClip} from './DemoProvider';
export function demoIdentity(modelId:string,voiceKey:string|null,options:Options){return JSON.stringify([modelId,voiceKey,Object.entries(options).sort(([a],[b])=>a.localeCompare(b))]);}
export function matchingDemo(clip:DemoClip|null|undefined,model:string,voice:string|null,options:Options,requireOptions=false){
 if(!clip||clip.model_id!==model||clip.voice_key!==voice)return null;
 const proved=clip.options!==null&&typeof clip.options==='object'&&!Array.isArray(clip.options);
 if(requireOptions&&!proved||clip.options!=null&&!proved)return null;
 if(proved&&demoIdentity(model,voice,clip.options!)!==demoIdentity(model,voice,options))return null;
 return clip;
}
