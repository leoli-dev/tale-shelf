import {Icon} from "./Icon";
import './AudioDownload.css';

export function AudioDownload({id,label,src,extension='mp3',text=false}:{
  id:string; label:string; src?:string; extension?:'mp3'|'wav'|'txt'; text?:boolean;
}){
  const name=label.replace(/[\\/:*?"<>|\u0000-\u001f]/g,'_').trim().slice(0,60)||'TaleShelf';
  const title='下载'+(extension==='txt'?'文本':'音频')+' · '+label;
  return <a className="audio-download" aria-label={title} title={title}
    href={src??`/api/v1/audio/${encodeURIComponent(id)}/file`}
    download={`${name}-${id.slice(0,8)}.${extension}`}
    onClick={event=>event.stopPropagation()} onKeyDown={event=>event.stopPropagation()}>
    <Icon name="download"/>{text&&'下载'}
  </a>;
}
