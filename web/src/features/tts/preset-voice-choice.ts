import {voicesView,type UserVoice} from './audio-data.ts';
import type {Api} from './types';

export function createVoiceChoiceScope(){
 let revision=0,abort:AbortController|null=null;
 function cancel(){revision++;abort?.abort();abort=null;}
 return{cancel,begin(){cancel();const own=revision,controller=new AbortController();abort=controller;return{signal:controller.signal,current:()=>revision===own&&!controller.signal.aborted};}};
}
export async function findModelVoice(api:Api,id:string,voice:string,signal:AbortSignal):Promise<UserVoice|null>{
 let cursor:string|null=null;const seen=new Set<string>();
 do{
  if(signal.aborted)throw new DOMException('Voice selection changed','AbortError');
  const page=voicesView(await api.request('/admin/tts/models/{id}/voices',{pathParams:{id},query:{q:voice,...(cursor?{cursor}:{})},signal}));
  if(signal.aborted)throw new DOMException('Voice selection changed','AbortError');
  const exact=page.items.find(v=>v.voice_key===voice);if(exact)return exact;
  cursor=page.next_cursor;if(cursor){if(seen.has(cursor))throw Error('声音列表游标没有前进，请重试。');seen.add(cursor);}
 }while(cursor);
 return null;
}
