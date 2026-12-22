import {AudioDownload} from '../../ui/AudioDownload';
import type {CSSProperties,MouseEvent} from 'react';
import type {Resume} from './resume-data';
import {BookCover} from '../../ui/BookCover';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {sectionUrl} from './data';
import './ResumeCard.css';
function ago(time:number){const minutes=Math.max(0,Math.floor((Date.now()-time)/60000));if(minutes<1)return '刚刚';if(minutes<60)return `${minutes} 分钟前`;if(minutes<1440)return `${Math.floor(minutes/60)} 小时前`;return new Date(time).toLocaleString('zh-CN',{month:'numeric',day:'numeric',hour:'2-digit',minute:'2-digit'});}
function clock(ms:number){const seconds=Math.floor(ms/1000);return `${Math.floor(seconds/60)}:${String(seconds%60).padStart(2,'0')}`;}
export function ResumeCardContent({r,busy=false,readingBusy=false,notice='',onRead,onListen,onRetry}:{r:Resume|null;busy?:boolean;readingBusy?:boolean;notice?:string;onRead?:(event:MouseEvent<HTMLAnchorElement>)=>void;onListen?:()=>void;onRetry?:()=>void}){
 if(!r)return notice?<p role="status">{notice}<Button onClick={onRetry}>重新读取</Button></p>:null;
 const listening=r.kind==='listen',label=listening?'继续收听':'继续阅读',ratio=listening?r.listen!.position_ms/r.listen!.duration_ms:r.read!.section_chars?r.read!.char_offset/r.read!.section_chars:0;
 return <section className="resume-card" aria-label="继续"><BookCover title={r.book_title} src={r.cover_url??undefined} variant="shelf"/><div className="resume-card-info"><span className="resume-card-kicker"><Icon name={listening?'headphones':'book'}/>{label} · {ago(r.updated_at_ms)}</span><h2>{r.book_title}</h2><span className="resume-card-where">{r.chapter_title} › {r.section_title}{r.listen?.voice_display_name&&' · '+r.listen.voice_display_name}</span><span className="resume-card-bar"><span className="resume-card-progress" aria-hidden="true"><span style={{'--progress':`${Math.min(100,Math.max(0,ratio*100))}%`} as CSSProperties}/></span>{listening?`${clock(r.listen!.position_ms)} / ${clock(r.listen!.duration_ms)}`:`本节读到 ${Math.round(ratio*100)}%`}</span></div><div className="resume-card-action">{r.listen&&<AudioDownload id={r.listen.rendition_id} label={r.section_title}/>}{listening?<Button variant="primary" aria-disabled={busy} aria-busy={busy} title={busy?'正在读取音频':undefined} onClick={onListen}><Icon name="play"/>{busy?'正在读取…':label}</Button>:<a className="ts-button ts-primary" aria-disabled={readingBusy} aria-busy={readingBusy} onClick={onRead} href={sectionUrl(r.book_id,r.chapter_id,r.section_id)+`?revision=${encodeURIComponent(r.read!.revision_id)}&offset=${r.read!.char_offset}`}><Icon name="book"/>{readingBusy?'正在读取…':label}</a>}</div>{notice&&<p className="resume-card-notice" role="status">{notice}</p>}</section>;
}
