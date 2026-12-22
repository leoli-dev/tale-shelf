import {useContext} from 'react';
import {TrailContext} from '../../features/navigation/TrailProvider';
import {buildTrail,type TrailItem} from '../../features/navigation/trail';
import {Breadcrumbs} from '../../ui/Breadcrumbs';
import {useState,useLayoutEffect,useRef,type ReactNode} from 'react';
import {Sheet} from '../../ui/Sheet';
import {Button} from '../../ui/Button';
import {Icon} from '../../ui/Icon';
import {Segmented} from '../../ui/Segmented';
import {paragraphDiff,type DiffParagraph} from '../../features/history/section-diff';
import {paragraphs} from '../../features/history/paragraph-offsets';
import type {Revision,Text} from '../../features/library/data';
import './Workspace.css';
export function Workspace({title,book,onBack,backLabel,children,footer,status}:{title:string;book:string;onBack:()=>void;backLabel:string;children:ReactNode;footer:ReactNode;status?:ReactNode}){
 const trail=useContext(TrailContext);
 const items:TrailItem[]=buildTrail(trail?.path??location.pathname,{bookTitle:book});
 return <Sheet open onClose={onBack} closeDisabled={false} closable={false} title={title} subtitle={book} subtitleKind="book" className="section-workspace" headerStart={<Breadcrumbs items={trail?.items??items} bookReturn={`/books/${location.pathname.split("/")[2]}`}/>} headerEnd={<><Button className="workspace-back" aria-label={backLabel} onClick={onBack}>{backLabel}</Button>{status&&<span className="workspace-status">{status}</span>}</>}><div className="workspace-content">{children}</div><footer className="workspace-footer">{footer}</footer></Sheet>;
}
export function Consequences({title,number,editing=false,readOnly=false}:{title:string;number:number;editing?:boolean;readOnly?:boolean}){return <aside className="workspace-edit-notes"><h2>{readOnly?'只读预览':editing?'只改这一节':'提交后会怎样'}</h2>{editing&&<p>其余节的文字和来源都不动。</p>}<ul className="workspace-effects"><li><Icon name="book"/><div><b>{readOnly?'只读，不影响当前正文':editing?`生成第 ${number+1} 版正文`:`这一节从第 ${number} 版到第 ${number+1} 版`}</b><p>{readOnly?'现有版本都留在历史里。':editing?`第 ${number} 版留在历史里，随时可读。`:`只替换「${title}」，节链接不变。`}</p></div></li></ul></aside>;}
export function DiffBody({title,chapter,position,before,after,number:baseNumber,readOnly=false}:{title:string;chapter:string;position:number;before:string;after:string;number:number;readOnly?:boolean}){
 const [view,setView]=useState('changes');const delta=paragraphDiff(before,after);
 function rows(values:DiffParagraph[],kind:string){return values.map(({text,number})=><div className={`diff-paragraph ${kind}`} key={`${kind}-${number}`}><span className="diff-index">第 {number} 段</span><div className="diff-text">{kind==='removed'?<del>{text||<br/>}</del>:kind==='added'?<ins>{text||<br/>}</ins>:text||<br/>}</div></div>);}
 function unchanged(values:DiffParagraph[],label:string){if(!values.length)return null;if(view==='full')return rows(values,'unchanged');return <details className="diff-fold"><summary aria-label={`${label}：未改动的 ${values.length} 段`}>未改动的 {values.length} 段</summary>{rows(values,'unchanged')}</details>;}
 return <div className="workspace-diff-layout"><section className="workspace-diff-pane"><div className="workspace-diff"><div className="workspace-diff-head"><div><h2>{title}</h2></div><Segmented label="差异显示" value={view} options={[{value:'changes',label:'只看改动'},{value:'full',label:'全文'}]} onChange={setView}/></div><div className="workspace-diff-content"><p className="diff-summary">{delta.changedCount} 段有改动，改后共 {Array.from(after).length.toLocaleString()} 字。</p>{unchanged(delta.leading,'前文')}{rows(delta.removed,'removed')}{rows(delta.added,'added')}{unchanged(delta.trailing,'后文')}{!delta.changedCount&&<p className="diff-no-change">内容没有变化</p>}</div></div></section><Consequences title={title} number={baseNumber} readOnly={readOnly}/></div>;
}
const origins:Record<Revision['origin'],string>={import_txt:'导入',paste:'粘贴',edit:'编辑',restore:'恢复'};
export function HistoryBody({title,chapter,position,versions,selected,body,current,detail,onSelect,error,loading,more,onMore}:{title:string;chapter:string;position:number;versions:Revision[];selected:string;body:Text|null;current:string;detail:boolean;onSelect:(id:string)=>void;error:ReactNode;loading:boolean;more:boolean;onMore:()=>void}){
 const heading=useRef<HTMLHeadingElement>(null),selectedRow=useRef<HTMLButtonElement>(null),previous=useRef(false);useLayoutEffect(()=>{if(!matchMedia('(max-width:767px)').matches)return;if(detail)heading.current?.focus({preventScroll:true});else if(previous.current)selectedRow.current?.focus({preventScroll:true});previous.current=detail;},[detail,selected,body?.revision_id]);
 return <div className={`workspace-history ${detail?'history-detail':'history-list'}`}><aside className="history-list-pane"><div className="history-intro">只列出「{title}」的版本，其余节不在这里。</div>{error}{loading&&!versions.length&&<p role="status">正在读取…</p>}{versions.map(v=><button ref={node=>{if(v.id===selected)selectedRow.current=node;}} className="history-version" key={v.id} aria-current={v.id===selected?'true':undefined} onClick={()=>onSelect(v.id)}><span className={`history-dot ${v.id===current?'current':''}`}/><span><b>第 {v.number} 版{v.id===current?'，当前版本':''}</b><small>{new Date(v.created_at_ms).toLocaleString('zh-CN')}</small><small>{origins[v.origin]}　{v.char_count.toLocaleString()} 字</small></span></button>)}{!loading&&!versions.length&&!error&&<p>还没有历史版本。</p>}{more&&<Button disabled={loading} onClick={onMore}>{loading?'正在读取…':'加载更多'}</Button>}</aside><article className="history-preview">{body?<><p className="history-preview-meta">{chapter}　›　第 {position+1} 节　›　第 {body.number} 版正文</p><h2 ref={heading} tabIndex={-1}>{title}，第 {body.number} 版</h2><div>{paragraphs(body.text).map(p=><p className="history-prose" key={p.start}>{p.text||<br/>}</p>)}</div></>:<p role="status">正在读取…</p>}</article></div>;
}
