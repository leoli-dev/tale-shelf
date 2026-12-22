import type { components, paths } from '../../api/schema';
import type { createApiClient } from '../../api/client';
export type Api = ReturnType<typeof createApiClient>;
export type Book = components['schemas']['BookDetail'];
export type Chapter = components['schemas']['ChapterDetail'];
export type Section = components['schemas']['SectionSummary'];
export type Detail = components['schemas']['SectionDetail'];
export type Text = components['schemas']['SectionText'];
export type Revision = components['schemas']['RevisionSummary'];
export type Summary = components['schemas']['BookSummary'];
export type Trashed = components['schemas']['TrashBook'];
export function message(e: unknown) { return e instanceof Error ? e.message : '请求未完成，请稍后再试。'; }
export {navigate} from '../navigation/navigation.ts';
export function sectionUrl(book: string, chapter: string, section: string) { return `/books/${book}/chapters/${chapter}/sections/${section}`; }
export function json(value: unknown, version?: number) { return { headers: { 'Content-Type': 'application/json', ...(version === undefined ? {} : { 'If-Match': `"${version}"` }) }, body: JSON.stringify(value) }; }
// Validate response structure before exposing generated DTOs to the view.
const object=(x: unknown): x is Record<string, unknown> => typeof x === 'object' && x !== null;
const integer=(x: unknown) => Number.isSafeInteger(x) && Number(x)>=0;
const named=(x: unknown): x is Record<string, unknown> => object(x)&&typeof x.id==='string'&&typeof x.title==='string';
export function book(value: unknown): Book {
 if(!named(value)||!integer(value.version)||typeof value.author!=='string'||!Array.isArray(value.chapters)||!value.chapters.every(c=>named(c)&&integer(c.version)&&Array.isArray(c.sections)&&c.sections.every(s=>named(s)&&integer(s.version)&&integer(s.char_count))))throw new Error('目录读取失败，请重新加载。');
 return value as Book;
}
export function detail(value: unknown): Detail {
 if(!named(value)||typeof value.book_id!=='string'||typeof value.chapter_id!=='string'||!object(value.current_revision)||typeof value.current_revision.id!=='string'||!integer(value.current_revision.number)||!integer(value.version))throw new Error('正文信息读取失败，请重新加载。');
 return value as Detail;
}
export function text(value: unknown): Text {
 if(!object(value)||typeof value.text!=='string'||typeof value.revision_id!=='string'||!integer(value.number)||!integer(value.char_count))throw new Error('正文读取失败，请重新加载。');
 return value as Text;
}
export function list<T>(value: unknown): {items:T[];next_cursor:string|null} {
 if(!object(value)||!Array.isArray(value.items)||!value.items.every(named)||(value.next_cursor!==null&&typeof value.next_cursor!=='string'))throw new Error('列表读取失败，请重新加载。');
 return value as {items:T[];next_cursor:string|null};
}
export async function all<T>(api: Api, path: keyof paths) {
 const items:T[]=[];let cursor:string|null=null;
 do { const page: {items:T[];next_cursor:string|null}=list<T>(await api.request(path,{query:cursor?{cursor,limit:'100'}:{limit:'100'}}));items.push(...page.items);cursor=page.next_cursor; } while(cursor);
 return items;
}
