import type {Book} from '../library/data.ts';
export function sectionPlayLabel(progress:{position_ms:number;completed:boolean}|null|undefined){
 if(!progress||progress.completed||progress.position_ms<1000)return '播放本节';
 const seconds=Math.floor(progress.position_ms/1000);
 const time=seconds>=3600?`${Math.floor(seconds/3600)}:${String(Math.floor(seconds/60)%60).padStart(2,'0')}:${String(seconds%60).padStart(2,'0')}`:`${Math.floor(seconds/60)}:${String(seconds%60).padStart(2,'0')}`;
 return `从 ${time} 继续`;
}
export function bookResumeLabel(book:Book,section:string){
 for(const chapter of book.chapters){const found=chapter.sections.find(s=>s.id===section);if(found)return `从 ${chapter.title} › ${found.title} 继续`;}
 return null;
}
