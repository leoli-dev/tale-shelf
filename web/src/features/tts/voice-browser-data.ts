import {parseItems,parseVoice,record,type Voice} from './types.ts';
import {voicesView,type UserVoice} from './audio-data.ts';
export type VoiceScope={providerId:string}|{adminModelId:string};
export type VoiceFilters={q:string;language:string;gender:string};
export type VoiceFacets={languages:{code:string;count:number}[];unknown:number};
export function voiceBrowserQuery(filters:VoiceFilters,cursor?:string){return {...(filters.q?{q:filters.q}:{}),...(filters.language?{language:filters.language}:{}),...(filters.gender?{gender:filters.gender}:{}),...(cursor?{cursor}:{})};}
export function voiceBrowserPage(value:unknown,admin:boolean):{items:(Voice|UserVoice)[];cursor:string|null;facets:VoiceFacets}{
 if(!record(value)||(value.next_cursor!==null&&typeof value.next_cursor!=='string')||!record(value.facets)||!Array.isArray(value.facets.languages)||!Number.isSafeInteger(value.facets.unknown)||Number(value.facets.unknown)<0)throw Error();
 const languages=value.facets.languages.map(row=>{if(!record(row)||typeof row.code!=='string'||!row.code||!Number.isSafeInteger(row.count)||Number(row.count)<0)throw Error();return {code:row.code,count:Number(row.count)};});
 if(new Set(languages.map(v=>v.code)).size!==languages.length)throw Error();
 return {items:admin?parseItems(value,parseVoice):voicesView(value).items,cursor:value.next_cursor,facets:{languages,unknown:Number(value.facets.unknown)}};
}
