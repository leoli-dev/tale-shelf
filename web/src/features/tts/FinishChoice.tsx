import type {Finish} from './review-data';
import '../../ui/Form.css';

export type Completion=Finish|'manual';
export type Enrollment=Completion|'quick';

type Props<T extends Enrollment>={
  option:Finish;value:T;change:(value:T)=>void;locked:boolean;manual:boolean;
  max?:number;judge?:string|null;listening?:boolean;quick?:boolean;
};
export function FinishChoice<T extends Enrollment>({option,value,change,locked,manual,max,judge,listening,quick}:Props<T>){
  const local=option==='local'&&(value==='text'||value==='local');
  const prefix=listening?'听审后':'';
  return <>
    <label className="p0-label">疑点处理方式
      <select aria-label="处理剩余疑点" className="p0-select" disabled={locked} value={value}
        onChange={e=>change(e.target.value as T)}>
        {quick&&<option value="quick">快速检查，每段最多重读一次</option>}
        {judge&&<option value="text">文字模型择优，不用 Astra</option>}
        {option==='local'&&<option value="local">{prefix}本地重读择优，自动完成</option>}
        <option value="best">{prefix}仅用已有录音，自动完成</option>
        {manual&&<option value="manual">{prefix}暂停，留给我复核</option>}
      </select>
    </label>
    {local&&<p>VoiceStudio 每个问题段最多重读 2 次，含已有重读{max!=null?'，本次最多 '+max+' 次':''}。逐版做本地转写、声音检测和已启用的 HanziFlow 检查，通过就停。</p>}
    {value==='quick'?<>
      <p>疑似漏读、复读、数字错误、声音异常或有明确读音修正时，才在整节限额内重读。重读通过本地检查就直接采用。仍存疑时从可用录音中选一版，可能漏掉读音或语气问题。</p>
      <p>合成下一段时可同时转写和检查上一段。不逐段调用文字模型，收尾不再补读。</p>
    </>:value==='text'?<>
      <p><b>综合分析 · {judge}</b></p>
      <p>文字模型只看原文和检测数据。{max!=null?'复用已有分析。':''}每个新版本分析一次，有多版再比较一次。{!judge?.startsWith('local · ')&&'云端文字请求会产生费用。'}</p>
      <p>存疑也会选一版。模型未选出时，按本地检测结果择优。</p>
    </>:value==='local'?<p>重读不调用 Astra 或文字模型。</p>
      :value==='best'?<p>根据已有检测结果择优，只有一版就保留。不再合成或转写。</p>:
        <p>仅采用明确通过的录音，其余进入「待复核」。</p>}
    {value!=='manual'&&<p>疑点写入报告。没有可用录音时才需手动处理。</p>}
  </>;
}
