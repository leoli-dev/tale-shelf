import { createPortal } from 'react-dom';
import { useEffect, useLayoutEffect, useId, useRef, useState, type FormEvent } from 'react';
import { ApiError, type createApiClient } from '../../api/client';
import type { components } from '../../api/schema';
import { Button } from '../../ui/Button';
import { Sheet } from '../../ui/Sheet';
import { Icon } from '../../ui/Icon';
import { Banner } from '../../ui/Banner';
import { ChoiceList, type Choice } from '../../ui/ChoiceList';
import { StatusChip } from '../../ui/StatusChip';
import '../../ui/Form.css';
import './Users.css';
type User=components['schemas']['AdminUser'];
type Api=ReturnType<typeof createApiClient>;
type Mode='create'|'edit'|'reset';
function parseUsers(value:unknown):User[]{
 if(!value||typeof value!=='object'||!('items' in value)||!Array.isArray(value.items))throw new Error('无法读取用户列表。');
 return value.items.map(item=>{if(!item||typeof item!=='object'||typeof item.id!=='string'||typeof item.username!=='string'||typeof item.display_name!=='string'||!['admin','user'].includes(item.role)||typeof item.active!=='boolean'||typeof item.must_change_password!=='boolean'||!Number.isSafeInteger(item.version))throw new Error('无法读取用户资料。');return item as User;});
}
function serverMessage(error:unknown){
 if(error instanceof ApiError){if(error.status===403)return '没有权限执行这个操作。';if(error.code==='LAST_ADMIN')return '至少要保留一位启用的管理员，不能降级或停用。';if(error.code==='USERNAME_EXISTS')return '这个用户名已被使用。';}
 return '请求没有完成，请检查网络后重试。';
}
export function Users({api,actor,headerActions}:{api:Api;actor:string;headerActions?:HTMLElement|null}){
 const pageTarget=useRef<HTMLElement>(null),successFocus=useRef(false);
 const [items,setItems]=useState<User[]|null>(null),[loading,setLoading]=useState(true),[error,setError]=useState(''),[notice,setNotice]=useState(''),[mode,setMode]=useState<Mode|null>(null),[target,setTarget]=useState<User|null>(null);
 useLayoutEffect(()=>{if(!mode&&successFocus.current){pageTarget.current?.focus();successFocus.current=false;}},[mode]);
 const known=items!==null,users=items??[];
 async function load(){if(!known)setLoading(true);try{const next=parseUsers(await api.request('/admin/users'));setItems(next);setError('');return next;}finally{setLoading(false);}}
 useEffect(()=>{let current=true;setItems(null);setError('');setLoading(true);void api.request('/admin/users').then(value=>{if(current)setItems(parseUsers(value));}).catch(()=>{if(current)setError('请求没有完成，请检查网络后重试。');}).finally(()=>{if(current)setLoading(false);});return()=>{current=false;};},[api]);
 function open(next:Mode,user:User|null=null){setError('');setNotice('');setTarget(user);setMode(next);}
 return <section className="users" aria-label="用户管理" tabIndex={-1} ref={pageTarget}>{headerActions&&createPortal(<Button variant="primary" onClick={()=>open('create')} disabled={loading||!known} aria-describedby="users-status-help" title={!known?'请先读取用户列表':loading?'正在读取用户列表':undefined}><Icon name="plus"/>{'\u00a0'}新建用户</Button>,headerActions)}<div className="users-heading"><h2>家庭成员{known&&` · ${users.length} 个账号`}</h2></div><p id="users-status-help" className="users-help">{loading?'正在读取用户列表…':!known?'尚未读取用户列表，请先重试。':''}</p><p role="status" className="users-status">{notice}</p>{error&&!mode&&<Banner kind="warn">{error}<Button disabled={loading} title={loading?'正在读取用户列表':undefined} onClick={()=>void load().catch(()=>setError('请求没有完成，请检查网络后重试。'))}>重试</Button></Banner>}<div className="p0-card" hidden={!loading&&!known}>{loading?<p role="status">正在读取用户…</p>:!known?null:users.length===0?<p>还没有用户。</p>:<div role="list">{users.map(user=><div className="p0-prow" role="listitem" key={user.id}><span className="kind" aria-hidden="true">{Array.from(user.display_name||user.username)[0]}</span><div className="grow"><b>{user.display_name}</b><small>{user.username}　{user.role==='admin'?'管理员':'用户'}{user.must_change_password?'　下次登录需改密码':''}</small></div><StatusChip kind={user.active?'ok':'offline'}>{user.active?'已启用':'已停用'}</StatusChip><div className="users-actions"><Button className="p0-small" onClick={()=>open('edit',user)} aria-label={`编辑${user.display_name}`}>编辑</Button><Button className="p0-small" onClick={()=>open('reset',user)} aria-label={`重置${user.display_name}的密码`}>重置密码</Button></div></div>)}</div>}</div>{mode&&<UserDialog mode={mode} target={target} items={users} actor={actor} api={api} onClose={()=>setMode(null)} onRefresh={async id=>{const next=await load();const fresh=next.find(user=>user.id===id);if(!fresh)throw new Error('用户不存在');setTarget(fresh);return fresh;}} onSuccess={async message=>{successFocus.current=true;setMode(null);setNotice(message);try{await load();}catch{setError('请求没有完成，请检查网络后重试。');}}}/>}</section>;
}
function UserDialog({mode,target,items,actor,api,onClose,onSuccess,onRefresh}:{mode:Mode;target:User|null;items:User[];actor:string;api:Api;onClose:()=>void;onSuccess:(message:string)=>Promise<void>;onRefresh:(id:string)=>Promise<User>}){
 const [display,setDisplay]=useState(target?.display_name??''),[username,setUsername]=useState(''),[role,setRole]=useState(target?.role??'user'),[active,setActive]=useState(target?.active?'active':'inactive'),[password,setPassword]=useState(''),[confirmation,setConfirmation]=useState(''),[busy,setBusy]=useState(false),[error,setError]=useState(''),[info,setInfo]=useState(''),[invalid,setInvalid]=useState<string>();
 const form=useRef<HTMLFormElement>(null);const errorId=useId(),roleId=useId(),stateId=useId();
 const last=target?.role==='admin'&&target.active&&items.filter(u=>u.role==='admin'&&u.active).length===1;
 const roleChoices:Choice[]=[{value:'user',label:'用户',help:last?'至少要保留一位启用的管理员':'只能使用自己的书库',disabled:last},{value:'admin',label:'管理员',help:'另外可以管理用户、语音来源和备份'}];
 const stateChoices:Choice[]=[{value:'active',label:'启用',help:'可以登录'},{value:'inactive',label:'停用',help:last?'至少要保留一位启用的管理员':target?.id===actor?'不能停用自己':'不能登录',disabled:last||target?.id===actor}];
 const unchanged=mode==='edit'&&display===target?.display_name&&role===target?.role&&(active==='active')===target?.active;
 function feedback(field:string,message:string){setError(message);setInvalid(field);form.current?.querySelector<HTMLInputElement>(`[name="${field}"]`)?.focus();}
 async function submit(event:FormEvent){event.preventDefault();if(busy||unchanged)return;setError('');setInfo('');setInvalid(undefined);
  if(mode==='create'&&!username.trim())return feedback('username','请填写用户名。');
  if(mode!=='reset'&&!display.trim())return feedback('display_name','请填写显示名。');
  if(mode!=='edit'&&!(Array.from(password).length>=12&&Array.from(password).length<=256))return feedback('password','临时密码须为 12–256 个字符。');
  if(mode!=='edit'&&password!==confirmation)return feedback('confirmation','两次输入的密码不一致。');
  setBusy(true);try{
   if(mode==='create')await api.request('/admin/users',{authorizationFeedback:'caller',method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({username,display_name:display,role,password})});
   else if(target)await api.request(mode==='edit'?'/admin/users/{id}':'/admin/users/{id}/reset-password',{authorizationFeedback:'caller',method:mode==='edit'?'PATCH':'POST',pathParams:{id:target.id},headers:{'content-type':'application/json',...(mode==='edit'?{'If-Match':`"${target.version}"`}:{})},body:JSON.stringify(mode==='edit'?{display_name:display,role,active:active==='active'}:{password})});
   await onSuccess(mode==='create'?'已新建用户':mode==='edit'?'已保存':'已重置密码');
  }catch(error){if(error instanceof ApiError&&error.status===412&&target){try{const fresh=await onRefresh(target.id);setDisplay(fresh.display_name);setRole(fresh.role);setActive(fresh.active?'active':'inactive');setInfo('这个账号已在别处修改，已刷新为最新内容。请重新操作一次。');}catch{setError('请求没有完成，请检查网络后重试。');}}else setError(serverMessage(error));}finally{setBusy(false);}
 }
 const title=mode==='create'?'新建用户':mode==='edit'?'编辑用户':'重置密码';
 const label=mode==='create'?'新建用户':mode==='edit'?'保存':'重置密码';
 const pending=mode==='create'?'正在新建…':mode==='edit'?'正在保存…':'正在重置…';
 const inputError=(name:string)=>({'aria-invalid':invalid===name||undefined,'aria-describedby':invalid===name?errorId:undefined});
 return <Sheet open onClose={onClose} closeDisabled={busy} title={title} subtitle={mode==='create'?'新账号第一次登录时必须修改密码。':`${target?.display_name}　${target?.username}`}><form ref={form} className="users-form" onSubmit={event=>void submit(event)} noValidate><fieldset disabled={busy}>{mode==='reset'&&<p className="users-consequence">这个账号现有的登录会全部失效，下次登录时必须修改密码。</p>}{mode==='create'&&<><label className="p0-label" htmlFor="user-username">用户名</label><input id="user-username" className="p0-input" name="username" data-initial-focus autoComplete="off" autoCapitalize="none" spellCheck={false} maxLength={64} value={username} onChange={e=>setUsername(e.target.value)} {...inputError('username')}/></>}{mode!=='reset'&&<><label className="p0-label" htmlFor="user-display">显示名</label><input id="user-display" className="p0-input" name="display_name" data-initial-focus={mode==='edit'||undefined} maxLength={64} value={display} onChange={e=>setDisplay(e.target.value)} {...inputError('display_name')}/><span className="p0-label" id={roleId}>角色</span><ChoiceList labelId={roleId} value={role} onChange={value=>setRole(value as 'admin'|'user')} choices={roleChoices} disabled={busy}/></>}{mode==='edit'?<><span id={stateId} className="p0-label">账号状态</span><ChoiceList labelId={stateId} value={active} onChange={setActive} choices={stateChoices} disabled={busy}/></>:<><label className="p0-label" htmlFor="user-password">临时密码</label><input id="user-password" className="p0-input" name="password" data-initial-focus={mode==='reset'||undefined} type="password" autoComplete="new-password" value={password} onChange={e=>setPassword(e.target.value)} {...inputError('password')}/><label className="p0-label" htmlFor="user-confirmation">确认临时密码</label><input id="user-confirmation" className="p0-input" name="confirmation" type="password" autoComplete="new-password" value={confirmation} onChange={e=>setConfirmation(e.target.value)} {...inputError('confirmation')}/><p className="p0-help">12–256 个字符。</p></>}{busy&&<p className="p0-help" role="status">正在提交，请稍候。</p>}{error&&<div className="users-feedback"><Banner kind="warn" id={errorId}>{error}</Banner></div>}{info&&<div className="users-feedback"><Banner icon="refresh">{info}</Banner></div>}<div className="row-end"><Button onClick={onClose} disabled={busy} title={busy?'正在提交，请稍候':undefined}>取消</Button><Button variant="primary" type="submit" disabled={busy||unchanged} title={busy?'正在提交，请稍候':unchanged?'没有需要保存的更改':undefined}>{busy?pending:label}</Button></div></fieldset></form></Sheet>;
}
