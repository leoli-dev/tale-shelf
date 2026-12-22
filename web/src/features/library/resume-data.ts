import type {components} from '../../api/schema';
import {detail,text,sectionUrl,type Api} from './data.ts';
export type Resume=components['schemas']['Resume'];
export function resumeView(value:unknown):Resume|null{
 if(value===undefined)return null;
 const r=value as Resume;
 if(!r||!['read','listen'].includes(r.kind)||!['book_id','book_title','chapter_id','chapter_title','section_id','section_title'].every(k=>typeof r[k as keyof Resume]==='string')||!(r.cover_url===null||typeof r.cover_url==='string')||!Number.isSafeInteger(r.updated_at_ms)||r.updated_at_ms<0||!(r.kind==='read'?r.listen===null&&r.read&&typeof r.read.revision_id==='string'&&Number.isSafeInteger(r.read.char_offset)&&r.read.char_offset>=0&&Number.isSafeInteger(r.read.section_chars)&&r.read.section_chars>=0:r.read===null&&r.listen&&typeof r.listen.rendition_id==='string'&&(r.listen.voice_display_name===undefined||typeof r.listen.voice_display_name==='string')&&Number.isSafeInteger(r.listen.position_ms)&&r.listen.position_ms>=0&&Number.isSafeInteger(r.listen.duration_ms)&&r.listen.duration_ms>0))throw Error('继续位置读取失败，请重试。');
 return r;
}
// Validate the displayed entry, rather than replacing its intent with a newer
// global checkpoint. Section detail supplies the current canonical chapter.
export async function readingResumeUrl(api:Api,r:Resume){
 if(r.kind!=='read'||!r.read)throw Error('阅读位置已更新，请重新选择。');
 const section=detail(await api.request('/sections/{id}',{pathParams:{id:r.section_id}}));
 if(section.id!==r.section_id||section.book_id!==r.book_id)throw Error('阅读位置已更新，请重新选择。');
 const revision=text(await api.request('/sections/{id}/text',{pathParams:{id:r.section_id},query:{revision_id:r.read.revision_id}}));
 if(revision.revision_id!==r.read.revision_id||r.read.char_offset>revision.char_count)throw Error('阅读位置已更新，请重新选择。');
 return sectionUrl(r.book_id,section.chapter_id,r.section_id)+`?revision=${encodeURIComponent(r.read.revision_id)}&offset=${r.read.char_offset}`;
}
