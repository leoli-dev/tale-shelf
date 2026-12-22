import type {Job} from '../../features/queue/data';
export const bookLink=(j:Job)=>`/books/${j.book_id}`;
export const chapterLink=(j:Job)=>`${bookLink(j)}/chapters/${j.chapter_id}`;
export const sectionLink=(j:Job)=>`${chapterLink(j)}/sections/${j.section_id}`;
export function QueueLinks({job:j}:{job:Job}){return <><a className="queue-section-link" href={sectionLink(j)} title={j.section_title??undefined}>{j.section_title}</a><small><a href={bookLink(j)} title={j.book_title??undefined}>{j.book_title}</a> › <a href={chapterLink(j)} title={j.chapter_title??undefined}>{j.chapter_title}</a></small></>;}
