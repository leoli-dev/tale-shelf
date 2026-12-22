import type {Section} from './data';
import './AudioStateIcon.css';
const labels={none:'还没有音频',current:'有音频',outdated_only:'只有旧版本正文的音频',queued:'排队中',running:'正在生成',failed:'生成失败'};
export function AudioStateIcon({audio}:{audio?: Pick<Section['audio'], 'state'>}){const state=audio?.state??'none',label=labels[state];return <span className={`p0-astate ${state==='outdated_only'?'outdated':state}`} role="img" aria-label={label} title={label}/>;}
