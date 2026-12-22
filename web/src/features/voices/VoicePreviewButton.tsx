import {useLayoutEffect,useRef} from 'react';
import {Icon} from '../../ui/Icon';
import {useDemo,type DemoClip} from '../tts/DemoProvider';
import '../tts/DemoButton.css';
import type {ReferenceVoice} from './data';

/** 已保存的参考声音可直接播放，无需另行生成试听片段。 */
export function voicePreviewClip(voice:ReferenceVoice):DemoClip{
 return {id:voice.id,status:'ready',model_id:'',voice_key:'',duration_ms:voice.duration_ms,error_message:null,file_url:voice.audio_url};
}

export function VoicePreviewButton({voice,compact=false}:{voice:ReferenceVoice;compact?:boolean}){
 const preview=useDemo();
 const control=useRef(Symbol('reference voice preview'));
 const latest=useRef(preview);latest.current=preview;
 useLayoutEffect(()=>()=>{latest.current.stop(control.current);},[]);
 const playing=preview.playing===voice.id,failed=preview.failed===voice.id;
 async function click(){
  if(playing){preview.stop();return;}
  const intent=preview.reserve(control.current);
  await preview.play(voicePreviewClip(voice),control.current,intent);
 }
 return <button className={`p0-demo ${playing?'playing':''} ${failed?'failed':''} ${compact?'rv-compact':''}`} type="button"
  aria-label={`${playing?'停止试听':failed?'试听失败，点击重试':'试听'}：${voice.name}`} aria-pressed={playing}
  onKeyDown={e=>e.stopPropagation()} onClick={e=>{e.stopPropagation();void click();}}>
  <span><Icon name={playing?'pause':failed?'warning':'play'}/></span>
 </button>;
}
