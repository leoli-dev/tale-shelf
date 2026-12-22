import {PasswordForm} from './Password';
import {useEffect,useState} from 'react';
import {createPortal} from 'react-dom';
import {Button} from '../../ui/Button';
import {ReaderSettings,PreferenceStatus} from '../../features/reading/ReaderSettings';
import type {RouteProps} from '../../routes';
import './Settings.css';
export function Settings({auth,message,headerActions}:RouteProps){
 const [password,setPassword]=useState(false);
 const [account,setAccount]=useState('');
 useEffect(()=>auth.subscribe(state=>{setAccount(state.user?`${state.user.display_name} · ${state.user.role==='admin'?'管理员':'用户'}`:'');}),[auth]);
 return <div className="reading-settings-page"><h1 className="sr">设置</h1>{headerActions?createPortal(<PreferenceStatus/>,headerActions):<PreferenceStatus/>}<section className="account-card"><h2>阅读与播放</h2><p>仅对你的账号生效。改动会自动保存，也可在阅读页的 Aa 面板调整。</p><ReaderSettings/></section><section className="account-card"><h2>账户</h2><p>{account}</p>{message&&!password&&<p role={message==='密码已修改。'?'status':'alert'}>{message}</p>}<Button aria-expanded={password} onClick={()=>setPassword(!password)}>修改密码</Button></section>{password&&<PasswordForm auth={auth} message={message} autoFocus/>}</div>;
}
