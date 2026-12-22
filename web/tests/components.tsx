// Development-only browser fixture, excluded from the production build.
import { createRoot } from 'react-dom/client';
import { useState } from 'react';
import { ConfirmDialog } from '../src/ui/ConfirmDialog';
import { Button } from '../src/ui/Button';
import '../src/style.css';
import '../src/shell.css';
const system=window.matchMedia('(prefers-color-scheme: dark)');const theme=()=>{document.documentElement.dataset.theme=system.matches?'dark':'light';};theme();system.addEventListener('change',theme);
function Fixture(){const[open,setOpen]=useState(false);return <><Button onClick={()=>setOpen(true)}>打开删除确认</Button><ConfirmDialog open={open} onClose={()=>setOpen(false)} onConfirm={()=>setOpen(false)} title="永久删除这一节？" subtitle="二、没有邮票的信"><p>将永久删除这一节的全部正文和 2 个历史版本，以及 3 个音频和 1 个书签，无法恢复。</p></ConfirmDialog></>;}
createRoot(document.getElementById('root')!).render(<Fixture/>);
