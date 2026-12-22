import type {Book,Chapter,Section} from './data';
export type Removal={kind:'book'|'chapter'|'section';chapter?:Chapter;section?:Section};
export function refreshedRemoval(r:Removal,fresh:Book):Removal|null{
 const chapter=fresh.chapters.find(c=>c.id===r.chapter?.id);
 if(!chapter)return null;
 if(r.kind==='chapter')return {...r,chapter};
 const section=chapter.sections.find(s=>s.id===r.section?.id);
 return section?{...r,chapter,section}:null;
}
export function removalChanged(before:Removal,after:Removal){
 const a=before.chapter!,b=after.chapter!;
 if(a.version!==b.version||a.title!==b.title||a.sections.length!==b.sections.length)return true;
 if(before.kind==='chapter')return a.sections.reduce((n,s)=>n+s.audio.rendition_count,0)!==b.sections.reduce((n,s)=>n+s.audio.rendition_count,0);
 return before.section!.version!==after.section!.version||before.section!.title!==after.section!.title||before.section!.audio.rendition_count!==after.section!.audio.rendition_count;
}
