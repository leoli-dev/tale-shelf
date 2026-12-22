// Real native playback, trusted paragraph activation, observed physical scroll.
module.exports=async({page,load,play,seek,settle,log,out})=>{
 const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
 const sample=()=>{
  const f=window.__reader,a=document.querySelector('audio:not([data-preview-audio])'),m=document.querySelector('.section-main'),nested=['auto','scroll'].includes(getComputedStyle(m).overflowY),s=nested?m:document.scrollingElement,rect=[...(CSS.highlights.get('taleshelf-current')||[])][0]?.getBoundingClientRect(),v=m.getBoundingClientRect(),top=nested?v.top:56,bottom=Math.min(nested?v.bottom:innerHeight,document.querySelector('.p0-player').getBoundingClientRect().top-12),index=f.words.findLastIndex(w=>w.start+f.shift<=a.currentTime);
  return {at:performance.now(),time:a.currentTime,paused:a.paused,index,scrollTop:s.scrollTop,max:s.scrollHeight-s.clientHeight,rect:rect?{top:rect.top,bottom:rect.bottom}:null,band:[top+(bottom-top)*.3,top+(bottom-top)*.7],audio:f.audioProgress.length,reading:f.progress.length};
 };
 await load(1440);await page.evaluate(()=>window.__reader.preferences({font_size:32,line_height:2.4}));await settle();await play();await seek(10);await page.waitForTimeout(1200);
 await page.evaluate(sample=>{
  window.fe17Sample=eval('('+sample+')');window.fe17Motion=[];window.fe17Commands=[];
  for(const target of [window,document.querySelector('.section-main')]){const original=target.scrollTo.bind(target);target.scrollTo=o=>{window.fe17Commands.push({...window.fe17Sample(),request:o});return original(o);};}
  const frame=()=>{window.fe17Motion.push(window.fe17Sample());window.fe17MotionFrame=requestAnimationFrame(frame);};frame();
 },sample.toString());
 await seek(80);
 await page.waitForFunction(()=>window.fe17Motion.some((s,i,a)=>i&&s.index!==a[i-1].index&&s.time>a[i-1].time&&s.time-a[i-1].time<.1&&Math.abs(s.scrollTop-a[i-1].scrollTop)>1&&s.rect&&(s.rect.top<s.band[0]||s.rect.bottom>s.band[1])),null,{timeout:3000});
 // Pick and activate a presently visible text node while the same owned motion
 // is still running. No focus(), DOM click(), or synthetic product handler.
 const point=await page.evaluate(()=>{const s=window.fe17Sample();const ps=[...document.querySelectorAll('.rl-body p[data-start]')];const p=ps.find(p=>{const r=p.getBoundingClientRect();return r.top>s.band[0]&&r.bottom<s.band[1];});const r=p?.querySelector('.reading-paragraph-text').getBoundingClientRect();return r?{x:r.left+Math.min(r.width/2,100),y:r.top+r.height/2,before:s}:null;});
 assert.ok(point,'visible paragraph inside moving viewport');await page.evaluate(()=>{window.fe17ActionSeeks=0;document.querySelector('audio:not([data-preview-audio])').addEventListener('seeking',()=>window.fe17ActionSeeks++);});await page.mouse.click(point.x,point.y);await page.locator('.rl-actrow').waitFor();
 const opened=await page.evaluate(()=>window.fe17Sample());await page.waitForTimeout(1100);
 const action=await page.evaluate(()=>{const s=window.fe17Sample(),r=document.querySelector('.rl-actrow')?.getBoundingClientRect(),m=document.querySelector('.section-main').getBoundingClientRect();return {...s,seeks:window.fe17ActionSeeks,row:r?{top:r.top,bottom:r.bottom}:null,area:[m.top,Math.min(m.bottom,document.querySelector('.p0-player').getBoundingClientRect().top-12)]};});
 assert.ok(action.row&&action.row.top>=action.area[0]&&action.row.bottom<=action.area[1],JSON.stringify(action));assert.ok(action.time>opened.time+.8);assert.equal(action.seeks,0,'paragraph action never seeks native playback');assert.equal(action.audio,opened.audio,'paragraph action never writes a seek');assert.ok(Math.abs(action.scrollTop-opened.scrollTop)<2,JSON.stringify({opened,action}));
 const motion=await page.evaluate(()=>{cancelAnimationFrame(window.fe17MotionFrame);return {frames:window.fe17Motion,commands:window.fe17Commands};});assert.equal(motion.commands.filter(c=>c.request.behavior==='smooth').length,1,'one owned long motion coalesces later word transitions');assert.ok(motion.commands.filter(c=>c.request.behavior==='smooth').every(c=>Math.abs(c.request.top-c.scrollTop)>1));fs.writeFileSync(path.join(out,'owned-motion-paragraph-action.json'),JSON.stringify({point,opened,action,...motion},null,2));log('natural-out-of-band-word-transition-during-owned-motion-and-trusted-paragraph-action',{opened,action,commands:motion.commands.length});
 // Reached physical bottom, with enough native audio tail to observe multiple
 // subsequent words without an ended event. No-op commands must stay absent.
 await load(1440);await page.evaluate(()=>window.__reader.preferences({font_size:32,line_height:2.4}));await settle();await page.emulateMedia({reducedMotion:'reduce'});await play();
 await page.evaluate(sample=>{window.fe17Sample=eval('('+sample+')');window.fe17Commands=[];for(const target of [window,document.querySelector('.section-main')]){const original=target.scrollTo.bind(target);target.scrollTo=o=>{window.fe17Commands.push({...window.fe17Sample(),request:o});return original(o);};}},sample.toString());
 const finalTime=await page.evaluate(()=>window.__reader.words.at(-6).start+.005);await seek(finalTime);
 await page.waitForFunction(()=>{const s=window.fe17Sample();return s.max>0&&Math.abs(s.scrollTop-s.max)<1;});
 const clamped=await page.evaluate(()=>({sample:window.fe17Sample(),commands:window.fe17Commands.splice(0)}));assert.ok(clamped.commands.some(c=>c.request.top>=clamped.sample.max-1),JSON.stringify(clamped));
 await page.waitForFunction(index=>window.fe17Sample().index>=index+2,clamped.sample.index);
 const later=await page.evaluate(()=>({sample:window.fe17Sample(),commands:window.fe17Commands}));assert.equal(later.sample.paused,false);assert.ok(Math.abs(later.sample.scrollTop-later.sample.max)<1);assert.equal(later.commands.length,0,JSON.stringify(later));log('physically-reached-bottom-suppresses-duplicate-no-motion-scroll-commands',{clamped,later});await page.emulateMedia({reducedMotion:'no-preference'});
 // Identical native-time windows, one genuine reading checkpoint opportunity
 // each, same codepoint anchor. Follow is held in the enabled case to isolate
 // paint from scroll; actual following motion is measured above.
 const traffic=[];
 for(const on of [false,true]){
  await load(1440);await play();await seek(40);await page.waitForTimeout(1000);
  if(!on)await page.getByRole('button',{name:'跟读',exact:true}).click();
  const box=await page.locator('.section-main').boundingBox();await page.mouse.move(box.x+box.width/2,350);await page.mouse.wheel(0,100);if(on)await page.getByRole('button',{name:'回到朗读位置',exact:true}).waitFor();await page.waitForTimeout(400);
  await page.evaluate(()=>{const p=document.querySelectorAll('.rl-body p[data-start]')[20],m=document.querySelector('.section-main');m.scrollTo({top:m.scrollTop+p.getBoundingClientRect().top-m.getBoundingClientRect().top-10,behavior:'instant'});window.__reader.player.seek(40);});
  await page.waitForFunction(()=>document.querySelector('audio:not([data-preview-audio])').currentTime>=40.1);
  const before=await page.evaluate(()=>{window.__bodyRenders=0;return {time:document.querySelector('audio:not([data-preview-audio])').currentTime,traffic:window.__reader.traffic.length};});
  await page.waitForFunction(()=>document.querySelector('audio:not([data-preview-audio])').currentTime>=42.65);
  const after=await page.evaluate(()=>({time:document.querySelector('audio:not([data-preview-audio])').currentTime,traffic:window.__reader.traffic,renders:window.__bodyRenders}));const writes=after.traffic.slice(before.traffic);traffic.push({on,before,end:after.time,writes,renders:after.renders});
 }
 for(const t of traffic){assert.ok(t.before.time<40.2&&t.end<42.75,JSON.stringify(t));assert.equal(t.writes.filter(w=>w.channel==='audio').length,0,JSON.stringify(t));assert.equal(t.writes.filter(w=>w.channel==='reading').length,1,JSON.stringify(t));}
 assert.equal(traffic[0].writes[0].body.char_offset,traffic[1].writes[0].body.char_offset);assert.ok(traffic[1].renders<=traffic[0].renders+3,JSON.stringify(traffic));fs.writeFileSync(path.join(out,'matched-native-progress-windows.json'),JSON.stringify(traffic,null,2));log('matched-native-time-and-checkpoint-opportunity-no-extra-audio-or-reading-PUT',traffic);
};
