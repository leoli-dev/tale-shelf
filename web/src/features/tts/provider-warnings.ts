import type {QueueView} from '../queue/data';
export type WarningProvider={id:string;label:string;health:string};
// Only the signed-in user's claim-eligible jobs justify queued-work language.
export function providerWarnings(providers:WarningProvider[],queue?:Pick<QueueView,'active'|'paused'>){
 return providers.flatMap(p=>{
  const jobs=queue?.active.filter(j=>j.provider_id===p.id)??[];
  const waiting=!!queue&&!queue.paused&&jobs.some(j=>['queued','retry_wait'].includes(j.status));
  const mixed=jobs.some(j=>!['queued','retry_wait'].includes(j.status));
  if(p.health==='auth_failed')return [{id:p.id,text:`${p.label} 的 API key 无效，${waiting?mixed?'排队中的任务已暂停排队。':'相关任务已暂停排队。':'暂不能开始新任务。'}请管理员到「语音来源」更新。`}];
  // Queue does not expose provider.enabled; health alone cannot promise claims.
  if(p.health==='offline'&&queue)return [{id:p.id,text:`${p.label} 离线。请管理员检查连接并确认来源已启用。`}];
  if(p.health==='offline')return [{id:p.id,text:`${p.label} 离线。电脑开机、服务启动后${waiting?mixed?'排队中的任务会自动继续。':'会自动继续。':'可以选择。'}`}];
  return [];
 });
}
