import type {CSSProperties} from 'react';
import {Button} from '../../ui/Button';
import {Segmented} from '../../ui/Segmented';
import {Scrubber} from '../../ui/Scrubber';
import {PaperControls} from './PaperControls';
import {Icon} from '../../ui/Icon';
import {usePreferences} from './PreferencesProvider';
import './ReaderSettings.css';

const styleOptions=[{value:'reading-room',label:'阅览室'},{value:'orbit-glass',label:'星轨琉璃'}] as const;

export function PreferenceStatus(){
 const c=usePreferences();
 return <div className="reader-settings-status" role="status" aria-live="polite" aria-atomic="true">
  {c.loading?<span>正在读取设置…</span>
   :c.error?<Button disabled={c.busy} title={c.busy?'正在读取设置，请稍候':undefined} onClick={()=>void c.retry().catch(()=>{})}>没能保存，重试</Button>
   :c.busy?<span>正在保存…</span>
   :c.notice==='✓ 已保存'?<span className="reader-settings-success"><Icon name="check"/><span>已保存</span></span>
   :<span>{c.notice}</span>}
 </div>;
}
export function ReaderSettings({reader=false}:{reader?:boolean}){
 const c=usePreferences(),p=c.prefs;
 return <div className={`reader-settings ${reader?'in-reader':'in-settings'}`}>
  {c.ready&&<div className="reader-settings-layout"><fieldset className="reader-settings-controls" aria-label={reader?'阅读设置':'阅读与播放'} disabled={c.loading||!c.writable} aria-busy={c.loading}>
   <div className="reader-settings-field"><span>界面主题</span><Segmented label="界面主题" value={p.style} options={styleOptions} onChange={style=>c.change({style})}/></div>
   <div className="reader-settings-field"><span>明暗模式</span><Segmented label="明暗模式" value={p.theme} options={[{value:'light',label:'浅色'},{value:'dark',label:'深色'},{value:'system',label:'跟随系统'}]} onChange={theme=>c.change({theme})}/></div>
   <PaperControls/>
   <div className="reader-settings-field"><span>字号</span><Scrubber label="正文字号（像素）" min={14} max={32} value={p.font_size} valueText={`${p.font_size} px`} onChange={font_size=>c.change({font_size})}/><output>{p.font_size} px</output></div>
   <div className="reader-settings-field"><span>行高</span><Scrubber label="正文行高" min={1.4} max={2.4} step={0.1} value={p.line_height} onChange={line_height=>c.change({line_height})}/><output>{p.line_height}</output></div>
   <div className="reader-settings-field"><span>字体</span><Segmented label="正文字体" value={p.font_family} options={[{value:'serif',label:'宋体'},{value:'sans',label:'黑体'}]} onChange={font_family=>c.change({font_family})}/></div>
   <div className="reader-settings-field"><span>正文宽度</span><Segmented label="正文宽度" value={p.reader_width} options={[{value:'narrow',label:'窄'},{value:'medium',label:'中'},{value:'wide',label:'宽'}]} onChange={reader_width=>c.change({reader_width})}/></div>
   {!reader&&<><div className="reader-settings-field"><span>默认播放速度</span><Segmented label="默认播放速度" value={String(p.playback_rate)} options={[0.75,1,1.25,1.5,2].map(rate=>({value:String(rate),label:`${rate}×`}))} onChange={rate=>c.change({playback_rate:Number(rate)})}/></div>
    {![0.75,1,1.25,1.5,2].includes(p.playback_rate)&&<p>当前默认速度：{p.playback_rate}×</p>}
    <p className="reader-settings-help">播放速度用于新打开的音频；已经在听的书沿用上次的速度。</p></>}
  </fieldset>{!reader&&<figure className="reader-settings-preview" aria-label="阅读效果预览" data-paper={p.reader_background} style={{'--paper':c.paper.variables['--paper'],'--paper-text':c.paper.variables['--paper-text'],'--reader-size':`${p.font_size}px`,'--reader-line':p.line_height,'--reader-font':`var(--${p.font_family})`,'--reader-width':`${{narrow:560,medium:680,wide:840}[p.reader_width]}px`,'--reader-preview-inset':`${{narrow:56,medium:40,wide:24}[p.reader_width]}px`,'--reader-preview-width':`${{narrow:560/840,medium:680/840,wide:1}[p.reader_width]*100}%`} as CSSProperties}>
   <header><Icon name="book"/><span className="reader-settings-preview-title">阅读效果</span><span className="grow"/><span>实时预览</span></header>
   <div className="reader-settings-preview-text"><h3>二、没有邮票的信</h3><p>潮水退去时，石阶才露出最后一级。阿岚沿着旧码头向东走，看见渡船上的灯还亮着。</p><p>她把信举到灯下，纸很薄，能看见里面折了三折。</p></div>
  </figure>}</div>}
  {c.error&&<p role="alert">{c.error}</p>}
 </div>;
}
