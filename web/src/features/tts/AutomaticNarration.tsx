import {useEffect,useState} from 'react';
import type {components} from '../../api/schema';
import type {Api} from '../library/data';
import {Button} from '../../ui/Button';
import {readingPolicy,type ReadingPolicy} from './reading-ai';
import {FinishChoice,type Enrollment} from './FinishChoice';
import './AutomaticNarration.css';

type Approval=components['schemas']['AutomaticNarration'];
type Preview=components['schemas']['BatchPreview'];
export type Policy=components['schemas']['WorkflowPolicy'];
type Props={api:Api;scope:string;locked:boolean;section?:string;preview?:Preview|null;policy?:Policy};

export function workflowPolicy(value:unknown){
  const v=value as Policy;
  if(!v||!Number.isSafeInteger(v.version)||v.version<1||!['disabled','standard','smart','required'].includes(v.mode)
    ||typeof v.ready!=='boolean'||typeof v.sends_data!=='boolean'||!['off','fallback','suspect','always'].includes(v.listen)
    ||!Number.isSafeInteger(v.limit)||v.limit<0||v.limit>6||!Array.isArray(v.steps)||v.steps.length>16
    ||v.steps.some(s=>typeof s!=='string'||!s||s.length>1024)||v.ready&&(v.mode==='disabled'||!v.steps.length)
    ||v.finish!=null&&(!['best','local'].includes(v.finish)||v.finish==='local'&&!v.limit)
    ||v.quick_steps!=null&&(!v.ready||v.listen!=='off'||v.finish!=='local'||!v.sends_data
      ||!Array.isArray(v.quick_steps)||!v.quick_steps.length||v.quick_steps.length>16
      ||v.quick_steps.some(s=>typeof s!=='string'||!s.trim()||s.length>1024))
    ||v.text_judge!=null&&(!v.finish||typeof v.text_judge!=='string'||!v.text_judge.trim()||v.text_judge.length>1024||!v.sends_data)
    ||v.listen!=='off'&&!v.sends_data)throw Error('invalid policy');
  return v;
}

export function useWorkflowPolicy(api:Api,scope:string){
  const [reply,setReply]=useState<{scope:string;value?:Policy}>();
  const [retry,setRetry]=useState(0);
  useEffect(()=>{
    setReply(undefined);
    if(!scope)return;
    const ctrl=new AbortController();
    api.request('/speech-workflow',{signal:ctrl.signal})
      .then(value=>{if(!ctrl.signal.aborted)setReply({scope,value:workflowPolicy(value)});})
      .catch(()=>{if(!ctrl.signal.aborted)setReply({scope});});
    return ()=>ctrl.abort();
  },[api,scope,retry]);
  const result=reply?.scope===scope?reply:undefined;
  return {policy:result?.value,waiting:!!scope&&!result,failed:!!result&&!result.value,
    refresh:()=>{setReply(undefined);setRetry(n=>n+1);}};
}

// Bind the one-time approval to this voice, manuscript revision, complete
// workflow and set of recipients, including the exact batch preview.
export function useAutomaticNarration({api,scope,locked,section,preview,policy}:Props){
  const [accepted,setAccepted]=useState('');
  const [choice,setChoice]=useState<Enrollment>();
  const preferred=policy?.quick_steps?'quick':policy?.text_judge&&policy.listen==='off'?'text':policy?.finish;
  const mode=policy?.finish?(choice==='local'&&policy.finish!=='local'||choice==='text'&&!policy.text_judge||choice==='quick'&&!policy.quick_steps?
    'manual':choice??preferred??'manual'):'manual';
  // The optional audio listener is always the last step in the policy.
  const steps=mode==='quick'?policy?.quick_steps:mode==='text'&&policy?.listen!=='off'?policy?.steps.slice(0,-1):policy?.steps;
  const [settings,setSettings]=useState<{section:string;value:ReadingPolicy}>();
  const [error,setError]=useState(false);
  const [retry,refresh]=useState(0);
  const active=!!scope;
  useEffect(()=>{setAccepted('');},[scope,policy?.version,section,preview?.automatic?.scope_token]);
  useEffect(()=>{
    setSettings(undefined);setError(false);
    if(!active||!section||!policy?.ready)return;
    const abort=new AbortController();
    api.request('/sections/{id}/reading-advice',{pathParams:{id:section},signal:abort.signal})
      .then(raw=>{if(!abort.signal.aborted)setSettings({section,value:readingPolicy(raw)});})
      .catch(()=>{if(!abort.signal.aborted)setError(true);});
    return ()=>abort.abort();
  },[section,api,active,policy?.ready,policy?.version,retry]);
  const info=section&&settings?.section===section?settings.value:undefined;
  const token=section?info?.revision_id:preview?.automatic?.scope_token;
  const amount=section?1:preview?.will_queue??0;
  const needsApproval=policy?.sends_data||!!policy?.limit;
  const signature=active&&policy?.ready&&Number.isSafeInteger(amount)&&amount>0&&amount<=32
    &&typeof token==='string'&&token.length>0&&token.length<=128&&token.trim()===token
    ?JSON.stringify([scope,section,token,policy,amount,mode]):'';
  const grant:Approval|undefined=signature&&policy&&token&&(!needsApproval||signature===accepted)
    ?{profile_id:'site-workflow',profile_version:policy.version,scope_token:token,consent:true,...mode==='manual'?{}:{finish:mode}}:undefined;
  return {active,grant,reset:()=>setAccepted(''),invalid:active&&!grant,control:active?
    <section className="auto-narration selected" aria-label="智能优化授权">
      <div className="auto-config">
        {!policy?.ready?<p role="alert">智能工作流暂不可用，请联系管理员核对服务和权限。</p>
          :error?<p role="alert">未能核对本节版本。<Button disabled={locked} onClick={()=>refresh(v=>v+1)}>重新读取</Button></p>
          :section&&!info?<p role="status">正在核对本节版本…</p>
          :!section&&!preview?<p role="status">正在核对批量范围…</p>
          :!signature?<p role="alert">{amount>32?'智能优化每批最多 32 节。':amount===0?'没有需要生成的章节。':'未能核对生成范围，请重新打开生成面板。'}</p>
          :<>
            <b>本次执行的步骤</b>
            <ol>{steps?.map((step,i)=><li key={i}>{step}</li>)}</ol>
            <p>长节自动分段，每节合成一份音频。启用分句或注音时，按正文长度分窗处理，每窗最多 12,160 个字符，同一模型可合并请求。合成和检查按段调用，收费服务可能多次计费。</p>
            {policy.listen!=='off'&&mode!=='text'&&<p className="auto-warning">GPT-6.3 Astra 听审非常昂贵。涉及听审的正文和音频将发往 OpenAI 官方 API。</p>}
            {!!policy.limit&&<p>首次优化每段最多重读{mode==='quick'||policy.limit===1?'一':'两'}轮，共可额外合成 {amount*policy.limit} 次。{policy.finish==='local'&&(mode==='local'||mode==='text')?'仍存疑的段落可继续本地补读，不受整节上限限制。':!policy.finish&&'仍存疑的片段会进入「待复核」。'}</p>}
            {policy.finish&&<FinishChoice<Enrollment> option={policy.finish} judge={policy.text_judge} listening={policy.listen!=='off'} value={mode} locked={locked} manual quick={!!policy.quick_steps}
              change={v=>{setChoice(v);setAccepted('');}}/>}
            {needsApproval&&<label className="p0-check auto-confirm">
              <input type="checkbox" checked={!!grant} disabled={locked} onChange={e=>setAccepted(e.target.checked?signature:'')}/>
              <span>同意按上列步骤处理{section?'本节':'这 '+amount+' 节'}{policy.sends_data?'，向列出的服务发送所需内容':''}{policy.limit?'，允许额外合成':''}{mode!=='manual'?'，自动完成并标记疑点':''}。
                <small>仅限本次任务。使用收费服务可能产生费用。</small>
              </span>
            </label>}
          </>}
      </div>
    </section>:null};
}
