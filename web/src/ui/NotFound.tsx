import {Signal} from './Signal';
import './NotFound.css';
export function NotFound(){return <section className="not-found"><Signal icon="search"/><p className="not-found-context">404</p><h1>找不到这个页面</h1><div className="not-found-card"><p>请检查地址，或回到书库。</p><a className="ts-button ts-primary" href="/library">返回我的书库</a></div></section>;}
