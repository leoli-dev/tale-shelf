import type {paths} from '../../api/schema';
import {sectionUrl} from '../library/data';
export type Bookmark=paths['/bookmarks']['get']['responses'][200]['content']['application/json']['items'][number];
export type Progress=paths['/books/{book_id}/reading-progress']['get']['responses'][200]['content']['application/json'];
export function positionUrl(p:Progress|Bookmark){return sectionUrl(p.book_id,p.chapter_id,p.section_id)+`?revision=${encodeURIComponent(p.revision_id)}&offset=${p.char_offset}${'excerpt' in p?'&bookmark=1':''}`;}
export function readingList<T extends Progress|Bookmark>(v:unknown):{items:T[];next_cursor:string|null}{const page=v as {items:T[];next_cursor:string|null};if(!page||!Array.isArray(page.items)||!(page.next_cursor===null||typeof page.next_cursor==='string')||!page.items.every(p=>p&&['book_id','book_title','chapter_id','chapter_title','section_id','section_title','revision_id'].every(k=>typeof p[k as keyof T]==='string')&&Number.isSafeInteger(p.char_offset)&&p.char_offset>=0&&typeof p.is_current_revision==='boolean'))throw Error('阅读记录读取失败，请重新读取。');return page;}
