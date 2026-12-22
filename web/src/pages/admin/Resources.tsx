import {useEffect,useState} from 'react';
import type {operations} from '../../api/schema';
import type {RouteProps} from '../../routes';
import {AudioDownload} from '../../ui/AudioDownload';
import {RemovalDialog} from './AlignmentFailures';
import {Button} from '../../ui/Button';
import {ConfirmDialog} from '../../ui/ConfirmDialog';
import {Banner} from '../../ui/Banner';
import {renditionDuration} from '../../features/tts/audio-presentation';
import '../../ui/Form.css';
import './Resources.css';

type List=operations['list_admin_resources'];
type Kind=List['parameters']['query']['kind'];
type Result=List['responses'][200]['content']['application/json'];
type Item=Result['items'][number];
const tabs:Record<Kind,string>={audio:'已生成语音',job:'处理中的任务',text:'上传文本',demo:'试听片段',voice:'参考声音',upload:'待导入文件'};
const states:Record<string,string>={alignment_failed:'字幕异常',pending:'待上传',needs_encoding:'待选编码',failed:'失败',running:'处理中',queued:'排队中',paused:'已暂停',owner_action:'待用户确认',retry_wait:'等待重试',pause:'正在暂停',cancel:'正在取消',review:'待复核',trash:'回收站',factory_running:'合成中',factory_confirming:'等待确认',factory_pending:'等待上传',factory_uploading:'正在上传',factory_publishing:'正在入库',factory_ready:'成品待入库'};
const actions={pause:'暂停',resume:'继续',cancel:'取消任务',delete:'删除',trash:'整书移入回收站',restore:'恢复整书'};
type Change={item:Item;action:keyof typeof actions};

export function Resources({api}:RouteProps){
 const [kind,setKind]=useState<Kind>('audio');
 return <section className="resources">
  <h1>资源管理</h1>
  <nav aria-label="资源类型">{(Object.keys(tabs) as Kind[]).map(key=>
   <Button key={key} aria-pressed={kind===key} variant={kind===key?'primary':undefined} onClick={()=>setKind(key)}>{tabs[key]}</Button>)}</nav>
  <ResourceList key={kind} api={api} kind={kind}/>
 </section>;
}

function ResourceList({api,kind}:{api:RouteProps['api'];kind:Kind}){
 const [q,setQ]=useState(''),[offset,setOffset]=useState(0),[refresh,setRefresh]=useState(0);
 const [data,setData]=useState<Result>(),[error,setError]=useState(''),[notice,setNotice]=useState('');
 const [target,setTarget]=useState<Change>(),[busy,setBusy]=useState(false);
 const reload=()=>setRefresh(n=>n+1);
 useEffect(()=>{
  if(busy||target)return;
  const abort=new AbortController();
  let timer:ReturnType<typeof setTimeout>;
  async function load(){
   try{
    const result=await api.request('/admin/resources',{query:{kind,q,offset:String(offset)},signal:abort.signal}) as Result;
    if(abort.signal.aborted)return;
    if(!Array.isArray(result.items))throw Error();
    if(!result.items.length&&offset){setOffset(n=>n-30);return;}
    setData(result);setError('');
   }catch{
    if(!abort.signal.aborted)setError('无法读取资源，请刷新重试。');
   }
   if(kind==='job'&&!abort.signal.aborted)timer=setTimeout(load,5000);
  }
  timer=setTimeout(load,q?250:0);
  return ()=>{abort.abort();clearTimeout(timer);};
 },[api,kind,q,offset,refresh,target,busy]);
 async function apply({item,action}:Change){
  if(busy)return;
  setBusy(true);setNotice('');setError('');
  try{
   await api.request('/admin/resources/{kind}/{id}/{action}',{method:'POST',
    pathParams:{kind:kind==='text'?'book':kind,id:item.book_id??item.id,action},
    headers:item.version===null?undefined:{'If-Match':`"${item.version}"`}});
   setNotice(actions[action]+'操作已提交。');setTarget(undefined);
  }catch(e){setNotice(e instanceof Error?e.message:'操作失败，请刷新重试。');setTarget(undefined);}
  finally{setBusy(false);}
 }
 function page(value:number){setOffset(value);setData(undefined);setError('');}
 return <>
  <div className="resource-tools">
   <input className="p0-input" type="search" value={q} placeholder="搜索用户、书名、名称或编号" aria-label="搜索所有用户的资源" maxLength={200}
    onChange={e=>{setQ(e.target.value);page(0);setNotice('');}}/>
   <Button onClick={reload}>刷新</Button>
   {kind==='job'&&<small>每 5 秒刷新</small>}
  </div>
  {kind==='text'&&<p>按节列出导入、粘贴和编辑的正文版本。回收和恢复会影响整本书。</p>}
  {kind==='upload'&&<p>已解码的文件可下载为 TXT。删除将取消同一次导入的所有文件。</p>}
  {kind==='demo'&&<p>试听片段可由多人共用，用户名为生成任务的发起人。</p>}
  {error&&<Banner kind="warn">{error}</Banner>}
  {notice&&<p role="status">{notice}</p>}
  {!data?!error&&<p role="status">正在读取…</p>:!data.items.length?<p className="p0-card">{q?'没有匹配的资源。':'暂无'+tabs[kind]+'。'}</p>:
   <ul className="p0-card resource-list">{data.items.map(item=>{
    const {id,state,owner,title,book,detail,duration,created}=item;
    const label=[book,title].filter(Boolean).join(' · ');
    const download=kind==='upload'?state==='ready':kind!=='job'||!!item.digest;
    const src='/api/v1/admin/resources/'+(kind==='job'?'review':kind)+'/'+encodeURIComponent(id)+(kind==='upload'?'?index='+item.file_index:item.digest?'?digest='+encodeURIComponent(item.digest):'');
    const button=(action:Change['action'])=><Button disabled={busy} title={busy?'正在处理，请稍候':undefined}
     onClick={()=>action==='pause'||action==='resume'?void apply({item,action}):setTarget({item,action})}>{kind==='upload'?'取消整批导入':actions[action]}</Button>;
    return <li key={id+'-'+item.file_index}>
     <div className="resource-info">
      <small><bdi>{owner}</bdi> · {new Date(created).toLocaleString('zh-CN')} · #{id.slice(0,8)}</small>
      <b><bdi>{label}</bdi></b>
      <small>{detail}{duration!==null&&' · '+renditionDuration(duration)}</small>
     </div>
     <div className="resource-actions">
      {states[state]&&<strong>{states[state]}</strong>}
      {download&&<AudioDownload id={id} label={label} src={src} text extension={kind==='text'||kind==='upload'?'txt':kind==='voice'?'wav':'mp3'}/>}
      {kind==='job'?state!=='cancel'&&<>
       {state==='paused'?button('resume'):['running','queued','retry_wait','factory_running','factory_confirming','factory_pending','factory_uploading','factory_publishing','factory_ready'].includes(state)&&button('pause')}
       {button('cancel')}</>:kind==='text'?button(state==='trash'?'restore':'trash'):button('delete')}
     </div>
    </li>;
   })}</ul>}
  {(offset>0||data?.more)&&<div className="resource-pages">
   {offset>0&&<Button onClick={()=>page(offset-30)}>上一页</Button>}第 {offset/30+1} 页
   {data?.more&&<Button onClick={()=>page(offset+30)}>下一页</Button>}</div>}
  {target?.item.state==='alignment_failed'?<RemovalDialog api={api} id={target.item.id} finish={msg=>{setTarget(undefined);setNotice(msg??'');}} revoke={()=>{setTarget(undefined);setData(undefined);reload();}}/>:target&&<ConfirmDialog open title={kind==='upload'?'取消整批导入？':actions[target.action]+'？'} label={actions[target.action]} danger={target.action!=='restore'} busy={busy} onClose={()=>setTarget(undefined)} onConfirm={()=>void apply(target)}>
   <p>用户 <bdi>{target.item.owner}</bdi> · <bdi>{target.item.book}</bdi> · <bdi>{target.item.title}</bdi>（#{target.item.id.slice(0,8)}）</p>
   <p>{kind==='upload'?'将永久删除这批导入中的所有暂存文件，已入库的书籍不受影响。':kind==='text'?'整本书的所有章节和音频将一起'+(target.action==='trash'?'移入该用户的回收站。':'恢复到该用户的书库。'):kind==='job'?'取消后将停止任务并清理未完成的生成；已入库的音频不受影响。':kind==='demo'?'删除共享试听会影响所有使用者，无法撤销。':'此文件将被永久删除，无法撤销。'}</p>
  </ConfirmDialog>}
 </>;
}
