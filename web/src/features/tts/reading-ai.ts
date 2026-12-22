import type {components} from '../../api/schema';

export type ReadingModel=components['schemas']['ReadingModel'];
export type ReadingCatalog=components['schemas']['ReadingCatalog'];
export type ReadingEdit=components['schemas']['ReadingModelEdit'];
export type ReadingPolicy=components['schemas']['ReadingPolicy'];
export type Advice=components['schemas']['ReadingAdvice'];

const text=(v:unknown,n=256):v is string=>typeof v==='string'&&v.length>0&&[...v].length<=n&&v.trim()===v&&!/[\u0000-\u001f\u007f]/u.test(v);
const number=(v:unknown,min=0,max=Number.MAX_SAFE_INTEGER):v is number=>typeof v==='number'&&Number.isSafeInteger(v)&&v>=min&&v<=max;
const sound=(s:string)=>/^[a-z]{1,8}[1-5]$/.test(s);
function check(value:unknown):asserts value{
  if(!value)throw Error('invalid reading response');
}
export function validModel(id:string){
  return text(id)&&/^[A-Za-z0-9._:@+/-]+$/.test(id)&&!id.startsWith('sk-')&&!id.includes('..');
}
export function validServiceUrl(value:string,originOnly=false){
  if(!text(value,512)||/[?#@\\\s]/.test(value))return false;
  try{
    const url=new URL(value);
    return ['http:','https:'].includes(url.protocol)&&!url.username&&!url.password&&(!originOnly||url.origin===value);
  }catch{return false;}
}
export function readingCatalog(value:unknown){
  const v=value as ReadingCatalog;
  check(v&&number(v.latency_ms)&&Array.isArray(v.models)&&v.models.length<=512
    &&!('api_key' in v)&&v.models.every(m=>validModel(m))
    &&new Set(v.models).size===v.models.length);
  return v;
}
function identity(v:ReadingPolicy['items'][number]|ReadingModel){
  return v&&(v.repair_limit===undefined||number(v.repair_limit,0,6))&&text(v.id,128)&&text(v.name,64)&&validModel(v.model)&&number(v.version,1)&&number(v.max_output_tokens,128,8192)
    &&!('api_key' in v)&&!('secret_envelope' in v);
}
export function readingModel(value:unknown){
  const v=value as ReadingModel;
  check(identity(v)&&['local','openai','deepseek','hanziflow','archived'].includes(v.service)&&validServiceUrl(v.base_url)&&!('endpoint_url' in v)&&number(v.timeout_seconds,5,300)
    &&[v.has_api_key,v.shared,v.enabled].every(b=>typeof b==='boolean')
    &&(!v.enabled||v.has_api_key||v.service==='hanziflow')&&(!v.shared||v.enabled));
  return v;
}
export function readingModels(value:unknown){
  const list=(value as {items:unknown[]})?.items;
  check(Array.isArray(list));
  const items=list.map(readingModel);
  check(new Set(items.map(i=>i.id)).size===items.length);
  return items;
}
export function readingPolicy(value:unknown){
  const v=value as ReadingPolicy;
  check(v&&text(v.revision_id,128)&&number(v.characters)&&number(v.max_characters,1)
    &&Array.isArray(v.items)&&v.items.every(x=>identity(x)&&validServiceUrl(x.recipient,true))
    &&new Set(v.items.map(x=>x.id)).size===v.items.length);
  return v;
}
export function readingResult(value:unknown,profile:{id:string;version:number},revision:string|null){
  const v=value as Advice;
  check(v&&v.profile_id===profile.id&&v.profile_version===profile.version&&v.revision_id===revision
    &&number(v.latency_ms)&&number(v.skipped)&&v.usage
    &&[v.usage.prompt_tokens,v.usage.completion_tokens,v.usage.total_tokens].every(x=>x===null||number(x))
    &&Array.isArray(v.checks)&&v.checks.length===(revision===null?6:0)
    &&v.checks.every(c=>c&&text(c.phrase,8)&&text(c.character,1)&&c.phrase.includes(c.character)&&text(c.expected)&&sound(c.expected)
      &&(c.actual===null||text(c.actual)&&sound(c.actual)))
    &&new Set(v.checks.map(c=>c.phrase)).size===v.checks.length
    &&Array.isArray(v.items)&&v.items.length<=32&&v.items.every(i=>{
      if(!i||!text(i.phrase,8)||!text(i.line,128)||!number(i.occurrences,1)||!/^\p{Script=Han}{2,8}$/u.test(i.phrase))return false;
      const [word,...sounds]=i.line.split(' ');
      return i.phrase===word&&sounds.length===[...word].length&&sounds.every(s=>s==='-'||sound(s))&&sounds.some(sound);
    })&&new Set(v.items.map(i=>i.phrase)).size===v.items.length);
  return v;
}
export function measurements(r:Advice){
  const u=r.usage;
  const times=(r.latency_ms/1000).toFixed(2)+' 秒';
  if([u.prompt_tokens,u.completion_tokens,u.total_tokens].every(n=>n===null))return times+' · 服务未报告用量';
  return times+' · 输入 '+(u.prompt_tokens??'—')+' / 输出 '+(u.completion_tokens??'—')+' / 合计 '+(u.total_tokens??'—')+' tokens';
}

// Only for display. The editor and generation wire continue to use numbered tones.
export function toneLabel(sound:string){
  const base=sound.slice(0,-1).replace('v','ü'),tone=Number(sound.at(-1));
  if(tone===5)return base;
  const index=base.includes('a')?base.indexOf('a'):base.includes('e')?base.indexOf('e')
    :base.includes('ou')?base.indexOf('ou'):Math.max(...['i','o','u','ü'].map(v=>base.lastIndexOf(v)));
  if(index<0||!(tone>=1&&tone<=4))return sound;
  return (base.slice(0,index+1)+['\u0304','\u0301','\u030c','\u0300'][tone-1]+base.slice(index+1)).normalize('NFC');
}
